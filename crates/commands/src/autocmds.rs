//! Nhóm lệnh tự động / spam — planner Rust cho AutoStep, router thực thi
//! các hiệu ứng Zalo, store và job nền.
//!
//! Tích hợp runtime hiện tại:
//!   - spam / spamsticker: Router giữ một job cho mỗi nhóm, có thể dừng bằng
//!     off; gửi tag qua send_message_with_mentions và sticker qua
//!     ZaloBot::send_sticker. Kho sticker dùng TTL 30 phút.
//!   - stk: Router tải nguồn, ghép avatar + decoration, cache preview/frame,
//!     render bảng danh mục bằng Canvas và gửi custom sticker qua ZaloBot.
//!   - autodown: cờ nhóm được lưu trong record JSON; listener gọi
//!     autodown_handle_event_concurrent khi tin nhắn khớp pipeline tải media.
//!   - autosend: trạng thái/giờ gửi được lưu trong record nhóm; listener có
//!     ticker 60 giây gọi Router::run_autosend_tick.
//!   - delmsg / autokick nằm ở eventcmds.rs và listener; game nằm ở fun.rs.
//!
//! Các planner trong file này không gọi trực tiếp Zalo API hoặc store.
//! Chúng trả về AutoStep để router thực hiện side effect và tạo Reply.
//! Những key nhóm chưa có field typed trong ThreadData được giữ qua cơ chế
//! merge JSON của store, không bị xóa khi cập nhật các field đã biết.
use crate::getdis;
use crate::Mention;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ===========================================================================
// Helper dùng chung
// ===========================================================================

/// `parseInt(s, 10)` của JS: dấu trừ tùy ý + các chữ số đầu chuỗi.
/// Khác `str::parse`: "5abc" → 5, "" → None, "abc" → None.
pub fn js_parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let v: i64 = digits.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// `parseFloat(s)` của JS: số thực ở đầu chuỗi ("1.5x" → 1.5).
pub fn js_parse_float(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let end: usize;
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while i < b.len() {
        match b[i] {
            b'0'..=b'9' => {
                seen_digit = true;
                i += 1;
            }
            b'.' if !seen_dot => {
                seen_dot = true;
                i += 1;
            }
            _ => break,
        }
    }
    end = i;
    if !seen_digit {
        return None;
    }
    s[..end].parse::<f64>().ok()
}

/// Hiển thị delay mili-giây theo giây như JS (`delay / 1000`):
/// 1500 → "1.5", 1000 → "1", 300 → "0.3".
pub fn fmt_delay_secs(delay_ms: u64) -> String {
    if delay_ms % 1000 == 0 {
        return format!("{}", delay_ms / 1000);
    }
    let mut s = format!("{:.3}", delay_ms as f64 / 1000.0);
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// Giờ Việt Nam (Asia/Ho_Chi_Minh = UTC+7 cố định, không DST), tính từ
/// unix timestamp — không cần crate chrono.
pub fn vn_parts_at(unix_secs: u64) -> (i32, u32, u32, u32, u32) {
    let local = unix_secs + 7 * 3600;
    let days = (local / 86_400) as i64;
    let secs_of_day = local % 86_400;
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m,
        d,
        (secs_of_day / 3600) as u32,
        ((secs_of_day % 3600) / 60) as u32,
    )
}

/// Thuật toán civil-from-days (Howard Hinnant): số ngày kể từ epoch
/// 1970-01-01 → (năm, tháng, ngày).
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y } as i32, m, d)
}

pub fn vn_now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ===========================================================================
// Bước tiếp theo cho router (`AutoStep`, theo mẫu `AdminStep`)
// ===========================================================================

/// Một bước của lệnh tự động/spam: text cần gửi + hiệu ứng router phải làm.
/// Thứ tự: router gửi `reply` trước (nếu có), rồi mới làm `effect`,
/// trừ các bước ghi rõ "ghi ... rồi gửi" thì làm hiệu ứng trước.
#[derive(Debug, Clone)]
pub enum AutoStep {
    /// Chỉ gửi text, xong việc.
    Reply(String),
    /// Gửi text kèm 1 file đính kèm (đường dẫn file đã có sẵn).
    ReplyWithAttachment { text: String, file: PathBuf },
    /// Dừng job spam đang chạy của thread này. Router tự tra job rồi
    /// format text bằng [`spam_stop_text`] / [`spam_no_job_text`].
    StopSpamJob,
    /// Dừng job spam sticker đang chạy của thread này. Router tự tra job
    /// rồi format text bằng [`sticker_stop_text`] / [`sticker_no_job_text`].
    StopStickerJob,
    /// Chạy job spam tin nhắn: router gửi `start_text` trước, rồi lặp:
    /// mỗi tick chọn câu (`custom_message` nếu có, không thì 1 câu ngẫu
    /// nhiên trong `sentence_pool`), dựng text kèm mention bằng
    /// [`build_spam_text`], gửi, đếm, đợi `delay_ms`; `times == 0` là
    /// không giới hạn (dừng bằng /spam off). Kết thúc: gửi
    /// [`spam_complete_text`] (hoặc [`spam_error_text`] khi lỗi).
    StartSpamJob {
        targets: Vec<String>,
        custom_message: Option<String>,
        sentence_pool: Vec<String>,
        times: i64,
        times_text: String,
        delay_ms: u64,
        start_text: String,
    },
    /// Chạy job spam sticker: router gửi `start_text` trước, rồi lặp mỗi
    /// 1200ms: chọn ngẫu nhiên 1 sticker trong `pool` rồi gửi qua
    /// `sendSticker` (cần wrapper zalo, xem mục 1 đầu file);
    /// `times == 0` là không giới hạn. Kết thúc: gửi
    /// [`sticker_complete_text`] (hoặc [`sticker_error_text`] khi lỗi).
    StartStickerJob {
        pool: Vec<StickerRef>,
        times: i64,
        times_text: String,
        start_text: String,
    },
    /// Cần (nạp lại) kho sticker trước khi làm tiếp. Router build kho
    /// (fetch catalog từ [`STICKER_STORE_URL`] + gọi
    /// `getStickerCategoryDetail` từng bộ, lọc bằng
    /// [`is_effect_sticker`]) rồi gọi lại hàm tương ứng:
    /// Test → [`spamsticker_test_text`], Reload → [`spamsticker_reload_text`],
    /// Start → [`spamsticker_start_with_pool`].
    NeedStickerPool { action: StickerPoolAction },
    /// Ghi 1 cờ vào ThreadData của thread rồi thôi (không gửi gì thêm).
    /// `key` là tên field trong ThreadData, `value` là giá trị JSON.
    /// Router/store áp dụng khi field đã có trong `ThreadData`
    /// (xem mục 3 đầu file).
    SetThreadFlag { key: &'static str, value: Value },
    /// Ghi 1 cờ vào ThreadData rồi gửi text.
    SetThreadFlagThenReply {
        key: &'static str,
        value: Value,
        text: String,
    },
    /// Bật/tắt autosend: ghi `auto_send` (+ `auto_send_hour` khi bật)
    /// vào ThreadData rồi gửi `text`; nếu `immediate` có giá trị thì
    /// gửi thêm 1 tin chào mừng ngay sau đó (kèm GIF nếu tải được —
    /// `gif_url` là URL ngẫu nhiên trong assets/autosend.json, tải lỗi
    /// thì chỉ gửi text như JS).
    SetAutosendThenReply {
        enabled: bool,
        hour_key: Option<String>,
        text: String,
        immediate: Option<AutosendSend>,
    },
    /// Hiện bảng mục khung Discord: router vẽ thẻ Canvas Aurora
    /// (lưới 3 cột × N hàng, 10 mục thật) rồi gửi kèm text mẫu
    /// (kèm @mention người gọi) — thay ảnh menu.jpg cũ.
    SendStkCategoryTable,
    /// Hiện chi tiết 1 mục: router tải ảnh xem trước từng khung
    /// trong mục (local cache trước, tải 1 lần rồi dùng lại), vẽ
    /// thẻ Canvas Aurora (lưới 5×4, mỗi trang 20 khung) rồi gửi.
    SendStkCategoryDetail { category_id: u32, page: u32 },
    /// Tạo sticker Discord khung `decoration_id`: router resolve nguồn
    /// media (URL ảnh/sticker/video được reply, hoặc avatar Zalo của
    /// người gửi lệnh nếu không reply media), rồi xử lý qua service
    /// Discord decoration (tải khung, ghép ảnh, gửi custom sticker —
    /// xem mục 4 đầu file).
    ProcessStk { decoration_id: u32 },
    /// /stk random: router chọn ngẫu nhiên 1 khung trong catalog rồi
    /// chạy như ProcessStk (kể cả video). Khi chế độ random màu của
    /// nhóm đang BẬT thì khung được ghép với màu đã đổi ngẫu nhiên
    /// (hue-shift, xem media::sticker_composite).
    ProcessStkRandom,
    /// /stk random mau on|off: bật/tắt chế độ random màu (RECOLOR
    /// khung) của nhóm — chỉ admin bot; mặc định TẮT. Router tự kiểm
    /// tra quyền + lưu cờ.
    SetStkRandomMauEnabled { enabled: bool },
    /// /stk random mau (không on/off): router vẽ thẻ Canvas báo trạng
    /// thái BẬT/TẮT của chế độ random màu trong nhóm + cách bật/tắt
    /// (không chạy random).
    SendStkRandomMauStatus,
    /// /stk top: router đọc đếm lượt dùng tuần này rồi vẽ thẻ Canvas
    /// top khung (không gọi mạng).
    SendStkTop,
    /// /stk đôi: router ghép avatar người gọi + người được tag vào
    /// chung 1 khung; `decoration_id: None` = khung ngẫu nhiên.
    ProcessStkDuo { decoration_id: Option<u32> },
    /// Tạo GIF khung `decoration_id` nhấp nháy (`/stk nhay <số>`):
    /// router resolve nguồn media Y HỆT `ProcessStk` (reply trước,
    /// fallback avatar, ảnh reply 404 → fallback avatar), rồi làm
    /// khung tĩnh chuyển động (nhịp phóng to-thu nhỏ + mờ nhẹ, 16
    /// frame × 100ms = vòng lặp 1.6s) và gửi bằng đường GIF sẵn có
    /// của bot (`ZaloBot::send_gif`).
    ProcessStkNhay { decoration_id: u32 },
    /// Như [`AutoStep::ProcessStk`] nhưng xuất file GIF động thay vì
    /// sticker WebP: router ghép khung rồi gửi qua đường GIF riêng
    /// của bot (`ZaloBot::send_gif`), kèm text SUCCESS có mention thật.
    ProcessStkGif { decoration_id: u32 },
    /// `/stk to|nhỏ <số>` / `/stk xoay <số> <độ>`: như
    /// [`AutoStep::ProcessStk`] (cùng đường resolve nguồn, recolor
    /// random màu, gửi sticker) nhưng biến đổi KHUNG trước khi ghép:
    /// `scale` ≠ 1.0 = phóng to/thu nhỏ quanh tâm (to = 1.25, nhỏ =
    /// 0.8), `rotate_degrees` ≠ 0 = xoay quanh tâm, giữ alpha, nền
    /// trong suốt. Avatar không đổi.
    ProcessStkTransform {
        decoration_id: u32,
        scale: f32,
        rotate_degrees: f32,
    },
}

/// Hành động cần kho sticker của spamsticker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickerPoolAction {
    /// Kiểm tra nguồn (không spam).
    Test,
    /// Nạp lại kho.
    Reload,
    /// Bật spam sticker, `times_arg` là args[1] thô (None = không nhập).
    Start { times_arg: Option<i64> },
}

/// 1 tin autosend gửi ngay (khi bật lần đầu): text + URL GIF trang trí
/// (tùy chọn — tải lỗi thì chỉ gửi text).
#[derive(Debug, Clone)]
pub struct AutosendSend {
    pub text: String,
    pub gif_url: Option<String>,
}

// ===========================================================================
// spam — plugins/commands/spam.js
// ===========================================================================

pub const SPAM_NAME: &str = "spam";
pub const SPAM_ALIASES: &[&str] = &["sp", "chui", "tag"];
pub const SPAM_ROLE: u8 = 2;
pub const SPAM_COOLDOWN_SECS: u64 = 5;
pub const SPAM_DEFAULT_TIMES: i64 = 20;
pub const SPAM_MAX_TIMES: i64 = 500;
pub const SPAM_DEFAULT_DELAY_MS: u64 = 1500;

/// Kết quả tách tham số /spam (port y hệt `parseArgs` trong spam.js).
#[derive(Debug, Clone, Default)]
pub struct SpamArgs {
    /// UID mục tiêu (10+ chữ số, không trùng).
    pub targets: Vec<String>,
    /// Ngôn ngữ đã chọn (tên file trong assets/spam/, chữ thường).
    pub langs: Vec<String>,
    /// Nội dung tự gõ (rỗng = lấy câu ngẫu nhiên trong folder).
    pub message: String,
    /// Số lần gửi (0 = không giới hạn).
    pub times: i64,
    /// Khoảng cách giữa 2 lần gửi (ms).
    pub delay_ms: u64,
}

/// Tách tham số /spam: @tag/uid | ngôn ngữ | nội dung | -t | -d.
/// `known_langs` là tên các ngôn ngữ đã nạp (chữ thường).
pub fn parse_spam_args(args: &[String], known_langs: &[String]) -> SpamArgs {
    let mut out = SpamArgs {
        times: SPAM_DEFAULT_TIMES,
        delay_ms: SPAM_DEFAULT_DELAY_MS,
        ..Default::default()
    };
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let lower = arg.to_lowercase();
        if lower == "-t" && i + 1 < args.len() {
            let t = js_parse_int(&args[i + 1]);
            out.times = match t {
                Some(v) if v >= 0 => v.min(SPAM_MAX_TIMES),
                _ => SPAM_DEFAULT_TIMES,
            };
            i += 2;
            continue;
        }
        if lower == "-d" && i + 1 < args.len() {
            let d = js_parse_float(&args[i + 1]);
            let secs = match d {
                Some(v) if v.is_finite() && v > 0.0 => v,
                _ => SPAM_DEFAULT_DELAY_MS as f64 / 1000.0,
            };
            let clamped = secs.clamp(0.3, 30.0);
            out.delay_ms = (clamped * 1000.0) as u64;
            i += 2;
            continue;
        }
        // UID (10+ số) hoặc ngôn ngữ (tên file tồn tại).
        if arg.len() >= 10 && arg.chars().all(|c| c.is_ascii_digit()) {
            if !out.targets.contains(arg) {
                out.targets.push(arg.clone());
            }
            i += 1;
            continue;
        }
        if known_langs.iter().any(|l| l == &lower) {
            if !out.langs.contains(&lower) {
                out.langs.push(lower);
            }
            i += 1;
            continue;
        }
        rest.push(arg.clone());
        i += 1;
    }
    out.message = rest.join(" ").trim().to_string();
    out
}

/// Nạp ngôn từ spam từ folder (port y hệt `loadWords` trong spam.js):
/// mỗi file `.txt` = 1 ngôn ngữ, mỗi dòng (bỏ trống + dòng `#`) = 1 câu.
///
/// QUIRK giữ nguyên như JS: folder assets/spam/ chứa cả `badwords.txt`
/// (từ cấm cho event guard) nên nó cũng bị nạp thành ngôn ngữ tên
/// "badwords" — JS làm vậy nên bản Rust giữ y hệt, không loại trừ riêng.
pub fn load_spam_words(dir: &Path) -> HashMap<String, Vec<String>> {
    let mut loaded: HashMap<String, Vec<String>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return loaded;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".txt") {
            continue;
        }
        let lang = name.trim_end_matches(".txt").to_lowercase();
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let lines: Vec<String> = content
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|t| !t.is_empty() && !t.starts_with('#'))
            .collect();
        if !lines.is_empty() {
            loaded.insert(lang, lines);
        }
    }
    loaded
}

/// Tên các ngôn ngữ đã nạp, xếp theo thứ tự chữ cái (ổn định để hiển
/// thị — JS dùng thứ tự đọc folder, thực tế cũng gần như xếp chữ cái).
pub fn spam_lang_names(words: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut names: Vec<String> = words.keys().cloned().collect();
    names.sort();
    names
}

fn spam_total_sentences(words: &HashMap<String, Vec<String>>) -> usize {
    words.values().map(|v| v.len()).sum()
}

/// Chọn 1 câu ngẫu nhiên (port y hệt `pickSentence` trong spam.js):
/// chọn ngôn ngữ trước rồi chọn câu → đều nhau giữa các ngôn ngữ.
/// `langs` rỗng = lấy ngẫu nhiên tất cả ngôn ngữ.
pub fn pick_sentence(
    words: &HashMap<String, Vec<String>>,
    langs: &[String],
) -> Option<String> {
    let mut rng = rand::thread_rng();
    let chosen: Vec<&String> = if langs.is_empty() {
        words.keys().collect()
    } else {
        langs.iter().filter(|l| words.contains_key(*l)).collect()
    };
    if chosen.is_empty() {
        return None;
    }
    let lang = chosen[rng.gen_range(0..chosen.len())];
    let pool = words.get(lang)?;
    pool.choose(&mut rng).cloned()
}

/// Dựng text tin spam kèm mention (port y hệt `buildText` trong spam.js):
/// "@." cho mỗi mục tiêu rồi " {message}". pos/len tính theo độ dài
/// chuỗi trước khi thêm nội dung (phần đầu toàn ký tự ASCII nên pos theo
/// byte = theo ký tự = theo UTF-16 code unit như JS).
pub fn build_spam_text(targets: &[String], message: &str) -> (String, Vec<Mention>) {
    let mut text = String::new();
    let mut mentions = Vec::new();
    for uid in targets {
        let pos = text.len();
        let name = "@.";
        text.push_str(name);
        mentions.push(Mention {
            // Mention GỬI ĐI (khác mention nhận vào từ event): Zalo chỉ cần
            // pos/uid/len để tag, không cần tên hiển thị nên `name` để rỗng.
            // Dùng chung kiểu đầy đủ `crate::Mention` thay vì struct riêng.
            uid: uid.clone(),
            name: String::new(),
            pos,
            len: name.len(),
        });
    }
    text.push(' ');
    text.push_str(message);
    (text, mentions)
}

/// Text khi dừng spam (router tra job đang chạy để lấy count).
pub fn spam_stop_text(count: i64, times_text: &str) -> String {
    format!("✅ Đã dừng spam (đã gửi {count}/{times_text}).")
}

/// Text khi không có spam nào đang chạy.
pub fn spam_no_job_text() -> String {
    "❌ Không có spam nào đang chạy.".to_string()
}

/// Text khi job spam chạy xong.
pub fn spam_complete_text(count: i64) -> String {
    format!("✅ Đã spam xong {count} lần.")
}

/// Text khi job spam lỗi giữa chừng.
pub fn spam_error_text() -> String {
    "❌ Lỗi khi gửi tin nhắn.".to_string()
}

fn spam_usage_text(prefix: &str, lang_list: &str) -> String {
    format!(
        "⚠️ Cách dùng:\n\
         {prefix}spam <@tag|uid> [ngôn ngữ] [tin nhắn] [-t n] [-d s]\n\
         {prefix}spam off — dừng\n\
         {prefix}spam reload — nạp lại ngôn ngữ\n\
         {prefix}spam list — xem ngôn ngữ\n\
         \n\
         🌐 Ngôn ngữ: {lang_list} (bỏ trống = tất cả)\n\
         📌 Ví dụ:\n\
         • /spam @bạn → 20 lần, câu ngẫu nhiên mọi ngôn ngữ\n\
         • /spam @bạn en → chỉ tiếng Anh\n\
         • /spam @bạn vi en → pha tiếng Việt + Anh\n\
         • /spam @bạn Xin chào -t 5 -d 1 → nội dung tự gõ\n\
         • /spam @bạn -t 0 → không giới hạn (dừng bằng /spam off)"
    )
}

/// Chạy lệnh /spam: trả về bước tiếp theo cho router.
/// - `mentions`: UID được tag trong tin nhắn gọi lệnh (router rút từ
///   event thô, tương đương `data.mentions` của JS).
/// - `spam_dir`: folder assets/spam (ngôn từ nạp từ đây).
/// - `is_running`: có job spam đang chạy trong thread này không (router
///   tra bảng job của nó — JS tra `running` Map).
/// - `prefix`: prefix lệnh (vd "/").
pub fn spam_plan(
    args: &[String],
    mentions: &[String],
    prefix: &str,
    spam_dir: &Path,
    is_running: bool,
) -> AutoStep {
    let sub = args
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // ===== TẮT =====
    if sub == "off" || sub == "stop" {
        return AutoStep::StopSpamJob;
    }

    // ===== NẠP LẠI NGÔN NGỮ =====
    if sub == "reload" || sub == "load" {
        let words = load_spam_words(spam_dir);
        let total = spam_total_sentences(&words);
        let names = spam_lang_names(&words);
        if total > 0 {
            return AutoStep::Reply(format!(
                "✅ Đã nạp {total} câu / {} ngôn ngữ: {}",
                names.len(),
                names
                    .iter()
                    .map(|l| l.to_uppercase())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        return AutoStep::Reply(
            "❌ Không đọc được câu nào trong assets/spam/ — kiểm tra folder.".to_string(),
        );
    }

    // ===== XEM NGÔN NGỮ =====
    if sub == "list" || sub == "lang" || sub == "langs" || sub == "info" {
        let words = load_spam_words(spam_dir);
        let names = spam_lang_names(&words);
        let total = spam_total_sentences(&words);
        let detail: Vec<String> = names
            .iter()
            .map(|l| format!("• {}: {} câu", l.to_uppercase(), words[l].len()))
            .collect();
        return AutoStep::Reply(format!(
            "📚 NGÔN NGỮ SPAM ({total} câu)\n{}\n\n\
             Cách dùng: {prefix}spam @bạn en (chỉ tiếng Anh)\n\
             Hoặc: {prefix}spam @bạn vi en zh (nhiều ngôn ngữ)\n\
             Không gõ ngôn ngữ = lấy ngẫu nhiên tất cả.",
            detail.join("\n")
        ));
    }

    // ===== Thu thập mục tiêu: tag trước, sau đó args =====
    let words = load_spam_words(spam_dir);
    let names = spam_lang_names(&words);
    let mut targets: Vec<String> = Vec::new();
    for uid in mentions {
        if !targets.contains(uid) {
            targets.push(uid.clone());
        }
    }
    let opts = parse_spam_args(args, &names);
    for t in &opts.targets {
        if !targets.contains(t) {
            targets.push(t.clone());
        }
    }

    if targets.is_empty() {
        let lang_list = names.join(" | ");
        return AutoStep::Reply(spam_usage_text(prefix, &lang_list));
    }

    if is_running {
        return AutoStep::Reply("⚠️ Spam đang chạy. Gõ /spam off để dừng.".to_string());
    }

    let using_folder = opts.message.is_empty();
    if using_folder && names.is_empty() {
        return AutoStep::Reply("❌ Không có câu spam nào trong assets/spam/.".to_string());
    }

    let times_text = if opts.times == 0 {
        "∞".to_string()
    } else {
        opts.times.to_string()
    };

    // Kho câu cho job: ngôn ngữ đã chọn, hoặc tất cả nếu không chọn.
    let sentence_pool: Vec<String> = if using_folder {
        let langs: Vec<&String> = if opts.langs.is_empty() {
            names.iter().collect()
        } else {
            opts.langs
                .iter()
                .filter(|l| words.contains_key(*l))
                .collect()
        };
        let mut pool = Vec::new();
        for l in langs {
            if let Some(list) = words.get(l) {
                pool.extend(list.iter().cloned());
            }
        }
        pool
    } else {
        Vec::new()
    };

    let lang_text = if using_folder {
        if opts.langs.is_empty() {
            format!(
                "câu ngẫu nhiên tất cả {} ngôn ngữ ({} câu)",
                names.len(),
                spam_total_sentences(&words)
            )
        } else {
            let count: usize = opts
                .langs
                .iter()
                .map(|l| words.get(l).map(|v| v.len()).unwrap_or(0))
                .sum();
            format!(
                "ngôn ngữ: {} ({count} câu)",
                opts.langs
                    .iter()
                    .map(|l| l.to_uppercase())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    } else {
        String::new()
    };

    let start_text = format!(
        "▶️ Bắt đầu spam {times_text} lần • mỗi {}s\n\
         👥 {} người • {}\n\
         Dừng: {prefix}spam off",
        fmt_delay_secs(opts.delay_ms),
        targets.len(),
        if using_folder {
            lang_text
        } else {
            format!("nội dung: {}", opts.message)
        }
    );

    AutoStep::StartSpamJob {
        targets,
        custom_message: if using_folder {
            None
        } else {
            Some(opts.message)
        },
        sentence_pool,
        times: opts.times,
        times_text,
        delay_ms: opts.delay_ms,
        start_text,
    }
}

// ===========================================================================
// spamsticker — plugins/commands/spamsticker.js
// ===========================================================================

pub const SPAMSTICKER_NAME: &str = "spamsticker";
pub const SPAMSTICKER_ALIASES: &[&str] = &["sst", "sticker"];
pub const SPAMSTICKER_ROLE: u8 = 2;
pub const SPAMSTICKER_COOLDOWN_SECS: u64 = 5;
pub const SPAMSTICKER_SEND_DELAY_MS: u64 = 1200;
pub const SPAMSTICKER_MAX_TIMES: i64 = 500;
pub const SPAMSTICKER_DEFAULT_TIMES: i64 = 100;
/// Nguồn danh mục sticker (public, không cần login) — core/stickerStore.js.
pub const STICKER_STORE_URL: &str = "https://stickers.zaloapp.com/sticker";
/// Số bộ sticker quét mỗi lần nạp kho (quét hết 214 bộ rất lâu).
pub const STICKER_MAX_CATES: usize = 24;
/// Kho sticker có hạn 30 phút rồi phải nạp lại.
pub const STICKER_POOL_TTL_MS: u64 = 30 * 60 * 1000;

/// 1 sticker hiệu ứng trong kho (port từ core/stickerStore.js `build`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StickerRef {
    pub id: String,
    #[serde(rename = "cateId")]
    pub cate_id: String,
    #[serde(rename = "type")]
    pub type_: i64,
    #[serde(rename = "effectId")]
    pub effect_id: i64,
}

/// Trạng thái kho sticker hiện tại (router giữ, truyền vào planner).
#[derive(Debug, Clone, Default)]
pub struct StickerPoolInfo {
    /// Số sticker trong kho (0 = chưa nạp).
    pub total: usize,
    /// Kho còn hạn dùng không (nạp trong 30 phút gần nhất).
    pub fresh: bool,
    /// Log chi tiết lần nạp gần nhất (tối đa 5 dòng).
    pub log: Vec<String>,
}

/// Sticker có hiệu ứng full màn hình không (port `isEffectSticker`):
/// có field effectId thì effectId > 0; không có thì fallback theo type
/// (sticker động type >= 1 cũng là loại nặng).
pub fn is_effect_sticker(effect_id: Option<i64>, type_: i64) -> bool {
    match effect_id {
        Some(v) => v > 0,
        None => type_ >= 1,
    }
}

/// Nhận diện danh sách sticker từ nhiều shape trả về của API Zalo
/// (port `extractStickers` trong core/stickerStore.js).
pub fn extract_stickers(response: &Value) -> Vec<Value> {
    if let Some(arr) = response.as_array() {
        return arr.clone();
    }
    if !response.is_object() {
        return Vec::new();
    }
    for key in ["stickers", "items", "data", "list", "result"] {
        if let Some(v) = response.get(key) {
            if let Some(arr) = v.as_array() {
                return arr.clone();
            }
            if let Some(items) = v.get("items").and_then(|x| x.as_array()) {
                return items.clone();
            }
        }
    }
    Vec::new()
}

/// Lấy danh sách ID các bộ sticker từ catalog public
/// (port `fetchCateIds` trong core/stickerStore.js). Router gọi hàm này
/// rồi gọi `getStickerCategoryDetail` từng bộ qua Zalo API (chưa có
/// wrapper trong zalo — xem mục 2 đầu file), lọc bằng
/// [`is_effect_sticker`] để build kho.
pub async fn fetch_sticker_catalog(
    client: &reqwest::Client,
) -> Result<Vec<String>, String> {
    let res = client
        .get(STICKER_STORE_URL)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    // Không dùng `Response::json` (cần feature `json` mà commands
    // không bật — chỉ rustls-tls + gzip): đọc text rồi parse tay.
    let body = res.text().await.map_err(|e| e.to_string())?;
    let data: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let sets = data
        .pointer("/value/all")
        .or_else(|| data.pointer("/value/hot"))
        .or_else(|| data.pointer("/value/popular"));
    let mut ids: Vec<String> = Vec::new();
    if let Some(arr) = sets.and_then(|v| v.as_array()) {
        for s in arr {
            if let Some(id) = s.get("id").and_then(|x| x.as_str()) {
                let id = id.to_string();
                if !id.is_empty() && !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    if ids.is_empty() {
        return Err("stickers.zaloapp.com không trả về bộ sticker nào".to_string());
    }
    Ok(ids)
}

/// Phân tích số lần spam sticker từ args[1] — port y hệt JS:
/// `parseInt(args[1])`, NaN hoặc < 0 → 100; `wanted || 500` rồi kẹp
/// tối đa 500; `wanted === 0` → không giới hạn (job.times = 0).
/// Trả về (job_times, times_text): job_times = 0 nghĩa là vô hạn.
pub fn parse_sticker_times(wanted: Option<i64>) -> (i64, String) {
    match wanted {
        None => (SPAMSTICKER_DEFAULT_TIMES, SPAMSTICKER_DEFAULT_TIMES.to_string()),
        Some(w) if w < 0 => (
            SPAMSTICKER_DEFAULT_TIMES,
            SPAMSTICKER_DEFAULT_TIMES.to_string(),
        ),
        Some(0) => (0, "∞ (tới khi off)".to_string()),
        Some(w) => {
            let times = w.min(SPAMSTICKER_MAX_TIMES);
            (times, times.to_string())
        }
    }
}

/// Text khi dừng spam sticker (router tra job đang chạy để lấy count).
pub fn sticker_stop_text(count: i64, times_text: &str) -> String {
    format!("✅ Đã dừng spam sticker (đã gửi {count}/{times_text}).")
}

/// Text khi không có spam sticker nào đang chạy.
pub fn sticker_no_job_text() -> String {
    "❌ Không có spam sticker nào đang chạy.".to_string()
}

/// Text khi job spam sticker chạy xong.
pub fn sticker_complete_text(count: i64) -> String {
    format!("✅ Đã spam xong {count} sticker hiệu ứng.")
}

/// Text khi job spam sticker lỗi giữa chừng (cắt tối đa 300 ký tự như JS).
pub fn sticker_error_text(count: i64, times_text: &str, err: &str) -> String {
    let msg = format!(
        "❌ Lỗi khi gửi sticker (đã gửi {count}/{times_text}) — Zalo có thể đang chặn.\n{err}"
    );
    msg.chars().take(300).collect()
}

/// Text kiểm tra nguồn sticker (test): 3 sticker mẫu đầu kho.
pub fn spamsticker_test_text(pool: &[StickerRef]) -> String {
    let sample: Vec<String> = pool
        .iter()
        .take(3)
        .enumerate()
        .map(|(i, s)| {
            format!(
                "{}. id={} cate={} type={} effect={}",
                i + 1,
                s.id,
                s.cate_id.chars().take(10).collect::<String>(),
                s.type_,
                if s.effect_id != 0 {
                    s.effect_id.to_string()
                } else {
                    "?".to_string()
                }
            )
        })
        .collect();
    format!(
        "✅ Nguồn sticker OK — {} sticker hiệu ứng\n{}\n\nGõ /spamsticker on để bắt đầu.",
        pool.len(),
        sample.join("\n")
    )
}

/// Text xem kho sticker (list): tổng số + trạng thái + log lần nạp gần
/// nhất khi kho rỗng (port y hệt nhánh list trong spamsticker.js).
pub fn spamsticker_stats_text(info: &StickerPoolInfo) -> String {
    let mut msg = format!(
        "📦 Kho sticker hiệu ứng: {} sticker\nTrạng thái: {}",
        info.total,
        if info.fresh {
            "sẵn sàng ✅"
        } else {
            "cần nạp lại (dùng /spamsticker reload)"
        }
    );
    if info.total == 0 {
        let log = if info.log.is_empty() {
            "(chưa nạp)".to_string()
        } else {
            info.log.join("\n")
        };
        msg.push_str(&format!("\n\n🔎 Log nạp gần nhất:\n{log}"));
    }
    msg
}

/// Text nạp lại kho thành công.
pub fn spamsticker_reload_text(pool_len: usize) -> String {
    format!("✅ Đã nạp {pool_len} sticker hiệu ứng từ stickers.zaloapp.com.")
}

/// Text nạp kho thất bại.
pub fn spamsticker_build_error_text(err: &str) -> String {
    format!("❌ Nạp sticker thất bại: {err}")
}

/// Text nạp kho thất bại ở nhánh test.
pub fn spamsticker_test_error_text(err: &str) -> String {
    format!("❌ Không nạp được sticker: {err}")
}

fn spamsticker_usage_text(prefix: &str) -> String {
    format!(
        "⚠️ Cách dùng:\n\
         {prefix}spamsticker on [số lần] — bật spam sticker hiệu ứng\n\
         {prefix}spamsticker off — tắt\n\
         {prefix}spamsticker list — xem kho sticker\n\
         {prefix}spamsticker test — kiểm tra nguồn (không spam)\n\
         {prefix}spamsticker reload — nạp lại kho\n\
         \n\
         Sticker hiệu ứng = loại bắn hiệu ứng full màn hình, gửi liên tiếp sẽ lag điện thoại."
    )
}

/// Chạy lệnh /spamsticker: trả về bước tiếp theo cho router.
/// - `pool`: trạng thái kho hiện tại (None = chưa từng nạp).
/// - `is_running`: có job spam sticker đang chạy trong thread này không.
/// Các nhánh test/reload/on trả về [`AutoStep::NeedStickerPool`] để
/// router build kho rồi gọi lại [`spamsticker_start_with_pool`] /
/// [`spamsticker_test_text`] / [`spamsticker_reload_text`].
pub fn spamsticker_plan(
    args: &[String],
    prefix: &str,
    is_running: bool,
    pool: Option<&StickerPoolInfo>,
) -> AutoStep {
    let sub = args
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // ===== TẮT =====
    if sub == "off" || sub == "stop" {
        return AutoStep::StopStickerJob;
    }

    // ===== KIỂM TRA NGUỒN (test 1 bộ, không spam) =====
    if sub == "test" || sub == "check" {
        return AutoStep::NeedStickerPool {
            action: StickerPoolAction::Test,
        };
    }

    // ===== XEM KHO =====
    if sub == "list" || sub == "info" || sub == "stats" {
        let info = pool.cloned().unwrap_or_default();
        return AutoStep::Reply(spamsticker_stats_text(&info));
    }

    // ===== NẠP LẠI KHO =====
    if sub == "reload" || sub == "load" {
        return AutoStep::NeedStickerPool {
            action: StickerPoolAction::Reload,
        };
    }

    // ===== BẬT =====
    if sub != "on" && sub != "start" && sub != "bat" {
        return AutoStep::Reply(spamsticker_usage_text(prefix));
    }

    if is_running {
        return AutoStep::Reply(
            "⚠️ Spam sticker đang chạy trong nhóm này. Gõ /spamsticker off để dừng."
                .to_string(),
        );
    }

    let times_arg = args.get(1).and_then(|s| js_parse_int(s));
    AutoStep::NeedStickerPool {
        action: StickerPoolAction::Start { times_arg },
    }
}

/// Sau khi router đã có kho sticker (build/ensure xong), gọi hàm này
/// cho nhánh `on` để lấy bước chạy job (port phần BẬT trong spamsticker.js).
/// Kho rỗng → trả text lỗi y hệt JS (throw trong `run()` của job).
pub fn spamsticker_start_with_pool(
    pool: &[StickerRef],
    times_arg: Option<i64>,
    prefix: &str,
) -> AutoStep {
    if pool.is_empty() {
        return AutoStep::Reply(
            "❌ Kho sticker rỗng — dùng /spamsticker reload.".to_string(),
        );
    }
    let (times, times_text) = parse_sticker_times(times_arg);
    let start_text = format!(
        "▶️ Bắt đầu spam {times_text} sticker hiệu ứng (kho {} sticker).\nTắt: {prefix}spamsticker off",
        pool.len()
    );
    AutoStep::StartStickerJob {
        pool: pool.to_vec(),
        times,
        times_text,
        start_text,
    }
}

// ===========================================================================
// stk — plugins/commands/stk.js → core/stk/command.js
// (Discord avatar decoration — 168 khung + 20 khung Premium miễn phí)
// ===========================================================================

pub const STK_NAME: &str = "stk";
pub const STK_ALIASES: &[&str] = &[];
pub const STK_ROLE: u8 = 0;
pub const STK_COOLDOWN_SECS: u64 = 0;
/// Repo GitHub chứa ảnh khung + menu (core/stk/assets.js).
/// JS cho phép override bằng env STK_DISCORD_RAW_BASE_URL.
pub const STK_RAW_BASE_URL: &str =
    "https://raw.githubusercontent.com/DEVTRAN07/Discord-decor/745a7ad1d155d03bda4466a92e52c3c578f279ab";

/// 1 khung Discord trong catalog (core/data/stkDiscord200.json).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StkDecoration {
    pub id: u32,
    pub name: &'static str,
    pub vi: &'static str,
    pub file: &'static str,
    pub icon: &'static str,
}

/// Tra khung theo số thứ tự (port `getDecoration` trong
/// core/stkDiscordService.js). 1–168 → catalog tĩnh; 201–220 → khung
/// Premium tĩnh (Discord Shop, ghép miễn phí); 221+ → khung mới /get
/// dis đã thêm vào overlay (xem `stk_overlay_add_new`).
/// Ngoài khoảng hoặc chưa có → None.
pub fn stk_decoration(id: u32) -> Option<&'static StkDecoration> {
    if (1..=168).contains(&id) {
        return STK_CATALOG.get((id - 1) as usize);
    }
    if (STK_PREMIUM_FIRST_ID..=STK_PREMIUM_LAST_ID).contains(&id) {
        return STK_PREMIUM_CATALOG.get((id - STK_PREMIUM_FIRST_ID) as usize);
    }
    stk_overlay_leaked_decoration(id)
}

/// URL ảnh khung: 1–168 → GitHub raw; 201–220 (Premium) → CDN Discord
/// gốc theo hash trong tên file; 221+ → URL đã lưu trong overlay
/// (CDN Discord, fallback elwey khi tải).
pub fn stk_frame_url(id: u32) -> Option<String> {
    if (1..=168).contains(&id) {
        return stk_decoration(id).map(|d| format!("{}/{}", STK_RAW_BASE_URL, d.file));
    }
    if (STK_PREMIUM_FIRST_ID..=STK_PREMIUM_LAST_ID).contains(&id) {
        return stk_decoration(id)
            .and_then(|d| getdis::frame_hash_of_file(d.file))
            .map(|h| getdis::elwey_frame_url_cdn(&h));
    }
    stk_overlay_url(id)
}

/// Số khung TĨNH trong catalog gốc (168) — KHÔNG phải tổng số khung
/// đang có. Tổng động (tĩnh + Premium + overlay /get dis) xem
/// `stk_total_frames()`.
pub const STK_TOTAL_FRAMES: usize = 168;

/// Id đầu/cuối của catalog khung Premium tĩnh (20 khung Discord Shop
/// lấy từ elwey.fr, ghép miễn phí — xem `STK_PREMIUM_CATALOG` ở cuối
/// file). Overlay /get dis gán id mới từ `STK_PREMIUM_LAST_ID + 1`.
pub const STK_PREMIUM_FIRST_ID: u32 = 201;
pub const STK_PREMIUM_LAST_ID: u32 = 220;
/// Số khung Premium tĩnh.
pub const STK_PREMIUM_TOTAL_FRAMES: usize = 20;

/// Tổng số khung thật đang có (catalog tĩnh 168 + Premium 20 + khung
/// overlay /get dis đã thêm). Thêm khung thì số tự tăng, bớt khung
/// khỏi overlay thì số tự giảm — không hardcode 168 ở bất kỳ chỗ hiển
/// thị nào.
pub fn stk_total_frames() -> usize {
    STK_CATALOG.len()
        + STK_PREMIUM_CATALOG.len()
        + stk_overlay_state()
            .read()
            .map(|s| s.raw.frames.len())
            .unwrap_or(0)
}

/// 1 mục (danh mục) khung theo chủ đề — tên mục lấy từ ảnh mẫu
/// user gửi 2026-11-27 ~09:21 (36 mục tham chiếu), chỉ giữ các mục
/// có khung thật; mục không có khung thật thì bỏ, đánh số lại liên
/// tục. Hiện 168 khung thật → 10 mục, mỗi mục 1 dải liên tục theo
/// chủ đề (kích thước khác nhau, xem `STK_CATEGORIES`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StkCategory {
    pub id: u32,
    pub name: &'static str,
    pub icon: &'static str,
    pub first_frame: u32,
    pub last_frame: u32,
}

/// Bảng mục thật (168 khung + mục Premium 20 khung = 188 khung).
/// Renumber 2026-12-03 (user chốt "renumber theo mục"): mỗi mục 1 dải
/// id LIÊN TỤC theo đúng chủ đề khung (không còn chia đều 20 khung/mục
/// như trước — khung được xếp theo tên/vi, giữ nguyên thứ tự các mục):
/// mục 1: 24 khung, 2: 12, 3: 8, 4: 18, 5: 7, 6: 10, 7: 42, 8: 10,
/// 9: 20, 10: 17, Premium: 20. Trong mỗi mục, khung giữ thứ tự id cũ
/// (ổn định). Khung Premium 201–220 KHÔNG đổi id.
/// Dedup 2026-12-05 (xoá khung trùng màu): catalog tĩnh 200 → 170;
/// đợt 2 cùng ngày xoá thêm 2 khung trùng màu (Shocked Green,
/// In Love Blue): tĩnh 170 → 168; giữa cuối catalog tĩnh (168) và
/// Premium (201) có khoảng trống 169–200 (id trống, không dùng).
pub const STK_CATEGORIES: &[StkCategory] = &[
    StkCategory { id: 1, name: "Anime & Biểu Cảm", icon: "🌸", first_frame: 1, last_frame: 24 },
    StkCategory { id: 2, name: "Ma Thuật & Nguyên Tố", icon: "🔮", first_frame: 25, last_frame: 36 },
    StkCategory { id: 3, name: "Tình Yêu & Huyền Bí", icon: "💖", first_frame: 37, last_frame: 44 },
    StkCategory { id: 4, name: "Cosplay & Dễ Thương", icon: "🐾", first_frame: 45, last_frame: 62 },
    StkCategory { id: 5, name: "Cảm Xúc & Năng Lượng", icon: "⚡", first_frame: 63, last_frame: 69 },
    StkCategory { id: 6, name: "Halloween & Lễ Hội", icon: "🎃", first_frame: 70, last_frame: 79 },
    StkCategory { id: 7, name: "Gaming & Quái Thú", icon: "🎮", first_frame: 80, last_frame: 121 },
    StkCategory { id: 8, name: "Chiến Binh & Cổ Tích", icon: "⚔️", first_frame: 122, last_frame: 131 },
    StkCategory { id: 9, name: "Thiên Nhiên & Ánh Trăng", icon: "🌙", first_frame: 132, last_frame: 151 },
    StkCategory { id: 10, name: "Động Vật & Mùa Hè", icon: "🍩", first_frame: 152, last_frame: 168 },
    StkCategory { id: 11, name: "Premium", icon: "👑", first_frame: 201, last_frame: 220 },
];

/// Tra mục theo số thứ tự 1–11. Ngoài khoảng → None.
pub fn stk_category(id: u32) -> Option<&'static StkCategory> {
    STK_CATEGORIES.iter().find(|c| c.id == id)
}

/// Tra mục TĨNH chứa khung `frame_id` (1–168, 201–220). Khung overlay (221+)
/// tra bằng `stk_category_view` (mục gộp). Ngoài khoảng → None.
pub fn stk_category_of(frame_id: u32) -> Option<&'static StkCategory> {
    STK_CATEGORIES
        .iter()
        .find(|c| frame_id >= c.first_frame && frame_id <= c.last_frame)
}

/// Bảng renumber theo mục 2026-12-03 (id GỐC pre-renumber → id sau
/// renumber, 1–200 song ánh). GIỮ LẠI chỉ để migrate đếm /stk top tuần
/// của nhóm chưa dùng /stk từ 01–03/12 (key vẫn theo id gốc, cùng bucket
/// tuần Nov 30–Dec 6): migrate v1 trước rồi mới áp bảng dedup (xem
/// `stk_migrate_top_counts_v1`). Không dùng cho gì khác.
pub const STK_FRAME_ID_RENUMBER_V1_20231203: &[(u32, u32)] = &[
    (1, 1), (2, 2), (3, 3), (4, 89), (5, 90), (6, 111), (7, 66), (8, 42), (9, 43), (10, 153),
    (11, 163), (12, 112), (13, 154), (14, 155), (15, 54), (16, 44), (17, 55), (18, 4), (19, 67), (20, 156),
    (21, 5), (22, 68), (23, 45), (24, 46), (25, 47), (26, 48), (27, 113), (28, 114), (29, 115), (30, 116),
    (31, 117), (32, 118), (33, 157), (34, 49), (35, 50), (36, 51), (37, 164), (38, 52), (39, 165), (40, 56),
    (41, 57), (42, 58), (43, 59), (44, 60), (45, 69), (46, 6), (47, 7), (48, 8), (49, 9), (50, 183),
    (51, 70), (52, 71), (53, 72), (54, 73), (55, 74), (56, 75), (57, 76), (58, 10), (59, 166), (60, 167),
    (61, 77), (62, 78), (63, 79), (64, 80), (65, 81), (66, 11), (67, 12), (68, 91), (69, 13), (70, 14),
    (71, 82), (72, 83), (73, 15), (74, 16), (75, 92), (76, 17), (77, 18), (78, 19), (79, 20), (80, 21),
    (81, 22), (82, 23), (83, 24), (84, 25), (85, 26), (86, 93), (87, 94), (88, 95), (89, 96), (90, 61),
    (91, 62), (92, 63), (93, 64), (94, 27), (95, 28), (96, 29), (97, 30), (98, 31), (99, 32), (100, 33),
    (101, 101), (102, 102), (103, 103), (104, 104), (105, 105), (106, 106), (107, 107), (108, 108), (109, 119), (110, 120),
    (111, 121), (112, 122), (113, 123), (114, 109), (115, 158), (116, 124), (117, 159), (118, 168), (119, 169), (120, 170),
    (121, 125), (122, 126), (123, 184), (124, 127), (125, 171), (126, 128), (127, 185), (128, 172), (129, 129), (130, 130),
    (131, 131), (132, 65), (133, 132), (134, 133), (135, 186), (136, 110), (137, 134), (138, 84), (139, 135), (140, 136),
    (141, 137), (142, 138), (143, 139), (144, 140), (145, 160), (146, 141), (147, 142), (148, 85), (149, 143), (150, 144),
    (151, 97), (152, 98), (153, 86), (154, 145), (155, 146), (156, 99), (157, 173), (158, 161), (159, 53), (160, 174),
    (161, 175), (162, 176), (163, 177), (164, 178), (165, 179), (166, 187), (167, 180), (168, 181), (169, 34), (170, 35),
    (171, 36), (172, 37), (173, 38), (174, 39), (175, 40), (176, 41), (177, 147), (178, 148), (179, 149), (180, 150),
    (181, 151), (182, 188), (183, 182), (184, 189), (185, 190), (186, 191), (187, 192), (188, 193), (189, 194), (190, 195),
    (191, 196), (192, 197), (193, 198), (194, 199), (195, 200), (196, 87), (197, 152), (198, 88), (199, 100), (200, 162),
];

/// Bảng đánh lại id khung tĩnh sau dedup trùng màu 2026-12-05:
/// `(id_cũ, id_mới)`, xếp theo id cũ (1–200) tăng dần. Khung giữ lại
/// giữ nguyên name/vi/file/icon — chỉ id + thứ tự trong `STK_CATALOG`
/// đổi. Khung trùng màu đã xoá (30 khung) map về id mới của khung
/// GỐC cùng nhóm (vd 15/16 → 1) để đếm /stk top tuần của bản màu
/// dồn về khung gốc thay vì mất. Premium 201–220 KHÔNG có trong bảng
/// (giữ nguyên id). Dùng để migrate dữ liệu cũ key theo id: đếm /stk
/// top tuần hiện tại (xem `stk_migrate_top_counts`). Trong mỗi mục,
/// id mới giữ thứ tự id cũ. (Bảng renumber theo mục 2026-12-03 cũ
/// đã thay bằng bảng này — dữ liệu top tuần hiện tại key theo id
/// sau renumber 2026-12-03, tức id cũ của bảng này.)
pub const STK_FRAME_ID_RENUMBER: &[(u32, u32)] = &[
    (1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6), (7, 7), (8, 8), (9, 9), (10, 10),
    (11, 11), (12, 12), (13, 13), (14, 14), (15, 1), (16, 1), (17, 15), (18, 15), (19, 15), (20, 9),
    (21, 6), (22, 6), (23, 16), (24, 16), (25, 17), (26, 17), (27, 3), (28, 3), (29, 3), (30, 3),
    (31, 18), (32, 18), (33, 18), (34, 19), (35, 20), (36, 21), (37, 22), (38, 23), (39, 24), (40, 25),
    (41, 26), (42, 27), (43, 28), (44, 29), (45, 30), (46, 31), (47, 32), (48, 33), (49, 34), (50, 35),
    (51, 36), (52, 37), (53, 38), (54, 39), (55, 40), (56, 41), (57, 42), (58, 43), (59, 44), (60, 45),
    (61, 39), (62, 39), (63, 39), (64, 39), (65, 46), (66, 47), (67, 48), (68, 49), (69, 50), (70, 48),
    (71, 48), (72, 48), (73, 51), (74, 52), (75, 53), (76, 54), (77, 55), (78, 56), (79, 57), (80, 57),
    (81, 57), (82, 58), (83, 59), (84, 60), (85, 61), (86, 62), (87, 63), (88, 64), (89, 65), (90, 66),
    (91, 67), (92, 66), (93, 65), (94, 65), (95, 65), (96, 65), (97, 68), (98, 69), (99, 70), (100, 71),
    (101, 72), (102, 73), (103, 74), (104, 75), (105, 76), (106, 77), (107, 78), (108, 79), (109, 80), (110, 81),
    (111, 82), (112, 83), (113, 84), (114, 85), (115, 86), (116, 87), (117, 88), (118, 89), (119, 90), (120, 91),
    (121, 92), (122, 93), (123, 94), (124, 95), (125, 96), (126, 97), (127, 98), (128, 99), (129, 100), (130, 101),
    (131, 102), (132, 103), (133, 104), (134, 105), (135, 106), (136, 107), (137, 108), (138, 109), (139, 110), (140, 111),
    (141, 112), (142, 113), (143, 114), (144, 115), (145, 116), (146, 117), (147, 118), (148, 119), (149, 120), (150, 121),
    (151, 122), (152, 123), (153, 124), (154, 125), (155, 126), (156, 127), (157, 128), (158, 129), (159, 130), (160, 131),
    (161, 132), (162, 133), (163, 134), (164, 135), (165, 136), (166, 137), (167, 138), (168, 139), (169, 140), (170, 141),
    (171, 142), (172, 143), (173, 144), (174, 145), (175, 146), (176, 147), (177, 148), (178, 149), (179, 150), (180, 151),
    (181, 152), (182, 153), (183, 154), (184, 155), (185, 156), (186, 157), (187, 158), (188, 159), (189, 160), (190, 161),
    (191, 162), (192, 163), (193, 163), (194, 164), (195, 165), (196, 166), (197, 167), (198, 168), (199, 169), (200, 170),
];

/// Id mới của khung tĩnh `old_id` sau dedup trùng màu (1–200).
/// Khung đã xoá trả về id mới của khung gốc cùng nhóm (để migrate
/// đếm top dồn về khung gốc). Premium (201–220) + overlay (221+)
/// giữ nguyên id → None (caller giữ id cũ). Ngoài khoảng → None.
pub fn stk_renumber_frame_id(old_id: u32) -> Option<u32> {
    STK_FRAME_ID_RENUMBER
        .binary_search_by_key(&old_id, |&(old, _)| old)
        .ok()
        .map(|i| STK_FRAME_ID_RENUMBER[i].1)
}

/// Id mới của khung tĩnh `old_id` sau renumber theo mục 2026-12-03
/// (id gốc pre-renumber → id sau renumber). Chỉ dùng cho migrate đếm
/// top tuần cũ (xem `stk_migrate_top_counts_v1`).
pub fn stk_renumber_frame_id_v1(old_id: u32) -> Option<u32> {
    STK_FRAME_ID_RENUMBER_V1_20231203
        .binary_search_by_key(&old_id, |&(old, _)| old)
        .ok()
        .map(|i| STK_FRAME_ID_RENUMBER_V1_20231203[i].1)
}

/// Migrate đếm /stk top (id khung → lượt dùng, tuần hiện tại) từ id cũ
/// sang id mới: key tĩnh 1–200 đổi theo bảng dedup, key Premium /
/// overlay giữ nguyên. Thuần — test được. Đếm của khung trùng màu
/// đã xoá dồn về khung gốc cùng nhóm (cộng dồn lượt dùng).
fn stk_migrate_counts_with(
    counts: &std::collections::HashMap<u32, u64>,
    table: &[(u32, u32)],
) -> std::collections::HashMap<u32, u64> {
    let mut out: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
    for (&id, &c) in counts.iter() {
        let new_id = table
            .binary_search_by_key(&id, |&(old, _)| old)
            .ok()
            .map(|i| table[i].1)
            .unwrap_or(id);
        *out.entry(new_id).or_insert(0) += c;
    }
    out
}

pub fn stk_migrate_top_counts(
    counts: &std::collections::HashMap<u32, u64>,
) -> std::collections::HashMap<u32, u64> {
    stk_migrate_counts_with(counts, STK_FRAME_ID_RENUMBER)
}

/// Migrate đếm /stk top từ key id GỐC pre-renumber (2026-12-03) sang id
/// sau renumber — chỉ chạy khi cờ `stk_top_renumbered` chưa bật (router
/// migrate lười). Sau bước này router áp tiếp bảng dedup.
pub fn stk_migrate_top_counts_v1(
    counts: &std::collections::HashMap<u32, u64>,
) -> std::collections::HashMap<u32, u64> {
    stk_migrate_counts_with(counts, STK_FRAME_ID_RENUMBER_V1_20231203)
}

/// Bảng đánh lại id khung tĩnh sau dedup trùng màu đợt 2 2026-12-05:
/// `(id_cũ, id_mới)`, xếp theo id cũ (1–170) tăng dần — id cũ là id sau
/// dedup đợt 1. Khung giữ lại map 1:1 trừ 2 khung xoá đợt 2 dồn về khung
/// gốc: Shocked (Green) 16 → Shocked Pulse 8, In Love (Blue) 17 → In
/// Love Hearts 7; khung sau 2 khung xoá dồn xuống 2 bậc (18 → 16, …,
/// 170 → 168). Premium 201–220 KHÔNG có trong bảng (giữ nguyên id).
/// Dùng để migrate dữ liệu đếm /stk top tuần key theo id đợt 1 (xem
/// `stk_migrate_top_counts_v2`). Bảng dedup đợt 1
/// (`STK_FRAME_ID_RENUMBER`) giữ nguyên cho dữ liệu key theo id cũ hơn.
pub const STK_FRAME_ID_RENUMBER_V2: &[(u32, u32)] = &[
    (1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6), (7, 7), (8, 8), (9, 9), (10, 10),
    (11, 11), (12, 12), (13, 13), (14, 14), (15, 15), (16, 8), (17, 7), (18, 16), (19, 17), (20, 18),
    (21, 19), (22, 20), (23, 21), (24, 22), (25, 23), (26, 24), (27, 25), (28, 26), (29, 27), (30, 28),
    (31, 29), (32, 30), (33, 31), (34, 32), (35, 33), (36, 34), (37, 35), (38, 36), (39, 37), (40, 38),
    (41, 39), (42, 40), (43, 41), (44, 42), (45, 43), (46, 44), (47, 45), (48, 46), (49, 47), (50, 48),
    (51, 49), (52, 50), (53, 51), (54, 52), (55, 53), (56, 54), (57, 55), (58, 56), (59, 57), (60, 58),
    (61, 59), (62, 60), (63, 61), (64, 62), (65, 63), (66, 64), (67, 65), (68, 66), (69, 67), (70, 68),
    (71, 69), (72, 70), (73, 71), (74, 72), (75, 73), (76, 74), (77, 75), (78, 76), (79, 77), (80, 78),
    (81, 79), (82, 80), (83, 81), (84, 82), (85, 83), (86, 84), (87, 85), (88, 86), (89, 87), (90, 88),
    (91, 89), (92, 90), (93, 91), (94, 92), (95, 93), (96, 94), (97, 95), (98, 96), (99, 97), (100, 98),
    (101, 99), (102, 100), (103, 101), (104, 102), (105, 103), (106, 104), (107, 105), (108, 106), (109, 107), (110, 108),
    (111, 109), (112, 110), (113, 111), (114, 112), (115, 113), (116, 114), (117, 115), (118, 116), (119, 117), (120, 118),
    (121, 119), (122, 120), (123, 121), (124, 122), (125, 123), (126, 124), (127, 125), (128, 126), (129, 127), (130, 128),
    (131, 129), (132, 130), (133, 131), (134, 132), (135, 133), (136, 134), (137, 135), (138, 136), (139, 137), (140, 138),
    (141, 139), (142, 140), (143, 141), (144, 142), (145, 143), (146, 144), (147, 145), (148, 146), (149, 147), (150, 148),
    (151, 149), (152, 150), (153, 151), (154, 152), (155, 153), (156, 154), (157, 155), (158, 156), (159, 157), (160, 158),
    (161, 159), (162, 160), (163, 161), (164, 162), (165, 163), (166, 164), (167, 165), (168, 166), (169, 167), (170, 168),
];

/// Id mới của khung tĩnh `old_id` sau dedup trùng màu đợt 2 (1–170).
/// Khung đã xoá đợt 2 trả về id mới của khung gốc (16 → 8, 17 → 7).
/// Premium (201–220) + overlay (221+) giữ nguyên id → None (caller giữ
/// id cũ). Ngoài khoảng → None.
pub fn stk_renumber_frame_id_v2(old_id: u32) -> Option<u32> {
    STK_FRAME_ID_RENUMBER_V2
        .binary_search_by_key(&old_id, |&(old, _)| old)
        .ok()
        .map(|i| STK_FRAME_ID_RENUMBER_V2[i].1)
}

/// Migrate đếm /stk top từ key id sau dedup đợt 1 (1–170) sang id sau
/// dedup đợt 2 (1–168) — chỉ chạy khi cờ `stk_top_deduped_v2` chưa bật
/// (router migrate lười). Đếm của 2 khung xoá đợt 2 dồn về khung gốc.
pub fn stk_migrate_top_counts_v2(
    counts: &std::collections::HashMap<u32, u64>,
) -> std::collections::HashMap<u32, u64> {
    stk_migrate_counts_with(counts, STK_FRAME_ID_RENUMBER_V2)
}


/// Chuỗi ví dụ tên khung của 1 mục ("Tai mèo, Tức giận, …") — lấy
/// 4 tên đầu trong mục, dùng cho thẻ Canvas bảng mục.
pub fn stk_category_examples(category_id: u32) -> String {
    let frames = stk_frames_in_category(category_id);
    let names: Vec<&str> = frames.iter().take(4).map(|d| d.vi).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("{}, …", names.join(", "))
}

// ===========================================================================
// Overlay khung /get dis — data/stk_catalog_extra.json
// ===========================================================================
//
// Catalog tĩnh (STK_CATALOG 168 khung + STK_CATEGORIES 10 mục) là hằng
// compile-time nên không thêm khung lúc chạy được. /get dis ghi khung
// mới vào file overlay JSON này (dưới `data/*` → gitignored, không vào
// commit), bot load lúc chạy + giữ trong bộ nhớ; mọi chỗ đọc catalog
// đều đi qua lớp gộp (tĩnh + overlay) nên /stk dùng được khung mới
// ngay mà không cần restart.
//
// Khung overlay trả về dạng `&'static StkDecoration` như catalog tĩnh
// (để pipeline /stk không phải đổi kiểu): chuỗi của overlay được
// `Box::leak` 1 lần khi load/thêm. Overlay chỉ load lại khi /get dis
// thêm khung mới (vài lần/ngày), mỗi lần rò tối đa ~100KB chuỗi cũ —
// chấp nhận được, có tiền lệ `Box::leak` trong codebase (eventcmds,
// fun). URL tải của khung overlay giữ riêng trong map id → URL.

/// 1 khung mới /get dis đã thêm (lưu trong overlay JSON).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StkOverlayFrame {
    pub id: u32,
    pub name: String,
    pub vi: String,
    pub file: String,
    pub icon: String,
    pub url: String,
    pub category_id: u32,
}

/// 1 mục MỚI do /get dis tạo (khung không trùng 10 mục cũ).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StkOverlayCategory {
    pub id: u32,
    pub name: String,
    pub icon: String,
}

/// Toàn bộ overlay (file `data/stk_catalog_extra.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StkOverlay {
    #[serde(default)]
    pub frames: Vec<StkOverlayFrame>,
    #[serde(default)]
    pub categories: Vec<StkOverlayCategory>,
}

/// Khung mới chờ gộp vào overlay (router dựng từ khung elwey đã tải
/// xong): `category_id` 1–10 = vào mục cũ; 0 = tạo mục mới tên
/// `new_category_name` (icon `new_category_icon`).
#[derive(Debug, Clone)]
pub struct NewStkFrame {
    pub hash: String,
    pub name: String,
    pub vi: String,
    pub file: String,
    pub icon: String,
    pub url: String,
    pub category_id: u32,
    pub new_category_name: String,
    pub new_category_icon: String,
}

/// Kết quả gộp khung mới vào overlay.
#[derive(Debug, Clone, Default)]
pub struct StkOverlayAddResult {
    pub added: Vec<StkOverlayFrame>,
    pub new_categories: Vec<StkOverlayCategory>,
    pub skipped: usize,
}

/// Trạng thái overlay trong bộ nhớ: dữ liệu thô (để lưu/gộp) +
/// bản leak `&'static` cho pipeline /stk + map URL tải.
struct StkOverlayState {
    raw: StkOverlay,
    leaked: &'static [StkDecoration],
    urls: HashMap<u32, &'static str>,
}

static STK_OVERLAY_STATE: OnceLock<RwLock<StkOverlayState>> = OnceLock::new();

fn stk_overlay_state() -> &'static RwLock<StkOverlayState> {
    STK_OVERLAY_STATE.get_or_init(|| RwLock::new(load_stk_overlay_state()))
}

/// Đường dẫn file overlay (mặc định `data/stk_catalog_extra.json`,
/// override bằng env `STK_OVERLAY_PATH` khi test).
pub fn stk_overlay_path() -> std::path::PathBuf {
    std::env::var("STK_OVERLAY_PATH")
        .or_else(|_| std::env::var("JT_STK_OVERLAY_PATH"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("data/stk_catalog_extra.json"))
}

fn stk_leak_str(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

fn build_stk_overlay_leaked(
    frames: &[StkOverlayFrame],
) -> (&'static [StkDecoration], HashMap<u32, &'static str>) {
    let mut decors: Vec<StkDecoration> = Vec::with_capacity(frames.len());
    let mut urls: HashMap<u32, &'static str> = HashMap::new();
    for f in frames {
        decors.push(StkDecoration {
            id: f.id,
            name: stk_leak_str(&f.name),
            vi: stk_leak_str(&f.vi),
            file: stk_leak_str(&f.file),
            icon: stk_leak_str(&f.icon),
        });
        urls.insert(f.id, stk_leak_str(&f.url));
    }
    (Box::leak(decors.into_boxed_slice()), urls)
}

/// Đổi tên file overlay cũ `a_<hash>.png` (thiếu id, do /get dis
/// trước đây ghi) về mẫu chuẩn `{id}_a_<hash>.png`. File đã đúng
/// mẫu thì giữ nguyên. Trả true nếu đổi tên khung nào.
/// Thuần, không IO — test được; `load_stk_overlay_state` gọi rồi
/// ghi lại đĩa khi có đổi tên, để lần sau không phải đổi nữa.
fn migrate_stk_overlay_filenames(frames: &mut [StkOverlayFrame]) -> bool {
    let mut changed = false;
    for f in frames.iter_mut() {
        if f.file.starts_with("a_") {
            if let Some(h) = getdis::frame_hash_of_file(&f.file) {
                let want = getdis::stk_overlay_file_name(f.id, &h);
                if f.file != want {
                    f.file = want;
                    changed = true;
                }
            }
        }
    }
    changed
}

/// Đọc overlay từ đĩa (thiếu/hỏng → rỗng, không làm sập bot).
/// Chỉ giữ khung hợp lệ (id > 200, đủ file/url/tên).
/// Backfill `vi` cho khung overlay cũ (thuần, không IO — test được):
/// khung fetch trước đây có `vi` == tên Anh hoặc rỗng (do /get dis
/// không dịch) thì dịch lại bằng `stk_translate_frame_name` (cùng
/// từ điển với lỗi 5); khung đã có `vi` tiếng Việt thì giữ nguyên;
/// từ chưa biết thì `vi` giữ tên gốc. Trả về true nếu đổi gì đó.
fn backfill_stk_overlay_vi(frames: &mut [StkOverlayFrame]) -> bool {
    let mut changed = false;
    for f in frames.iter_mut() {
        if f.vi == f.name || f.vi.trim().is_empty() {
            let vi = stk_translate_frame_name(&f.name);
            if vi != f.name && !vi.is_empty() {
                f.vi = vi;
                changed = true;
            }
        }
    }
    changed
}

/// Đánh lại id khung overlay (data/stk_catalog_extra.json) sau
/// renumber tĩnh: xếp overlay theo `(category_id, id_cũ)` rồi gán id
/// tiếp sau dải tĩnh + Premium (bắt đầu 221), KHÔNG chèn vào dải
/// tĩnh. File `{id_cũ}_a_{hash}.png` đổi tiền tố theo id mới (file
/// `a_{hash}.png` chưa có id thì để `migrate_stk_overlay_filenames`
/// lo sau). Trả true nếu đổi id/file khung nào.
/// Idempotent: id mới đơn điệu theo id cũ trong cùng mục + mục không
/// đổi nên lần load sau xếp lại đúng thứ tự cũ → gán lại đúng id cũ.
/// Thuần, không IO — test được; `load_stk_overlay_state` gọi rồi ghi
/// lại đĩa khi có đổi, để lần sau không phải đổi nữa.
fn migrate_stk_overlay_ids(frames: &mut [StkOverlayFrame]) -> bool {
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_by_key(|&i| (frames[i].category_id, frames[i].id));
    let mut changed = false;
    let mut next_id = STK_PREMIUM_LAST_ID + 1;
    for &i in &order {
        let old_id = frames[i].id;
        if old_id != next_id {
            // File theo mẫu `{id_cũ}_a_{hash}.png` → đổi tiền tố id.
            let prefix = format!("{old_id}_");
            if let Some(rest) = frames[i].file.strip_prefix(&prefix) {
                frames[i].file = format!("{next_id}_{rest}");
            }
            frames[i].id = next_id;
            changed = true;
        }
        next_id += 1;
    }
    // Giữ thứ tự trong file theo id mới (như trước khi migrate).
    frames.sort_by_key(|f| f.id);
    changed
}

fn load_stk_overlay_state() -> StkOverlayState {
    let mut raw: StkOverlay = std::fs::read_to_string(stk_overlay_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    raw.frames
        .retain(|f| f.id > 200 && !f.file.is_empty() && !f.url.is_empty() && !f.name.is_empty());
    raw.frames.sort_by_key(|f| f.id);
    raw.frames.dedup_by_key(|f| f.id);
    // Renumber 2026-12-03: overlay gán lại id 221+ theo (mục, id cũ)
    // TRƯỚC khi đổi tên file (để tên file theo id mới).
    let id_changed = migrate_stk_overlay_ids(&mut raw.frames);
    let file_changed = migrate_stk_overlay_filenames(&mut raw.frames);
    // Backfill `vi` cho khung cũ (lỗi 6): khung fetch trước đây có
    // `vi` == tên Anh (do /get dis không dịch) thì dịch lại bằng
    // vốn từ hiện tại; ghi đĩa 1 lần như migration tên file ở trên.
    let vi_changed = backfill_stk_overlay_vi(&mut raw.frames);
    if id_changed || file_changed || vi_changed {
        let _ = save_stk_overlay_state(&raw);
    }
    let (leaked, urls) = build_stk_overlay_leaked(&raw.frames);
    StkOverlayState { raw, leaked, urls }
}

/// Ghi overlay xuống đĩa (ghi file tạm rồi rename để không ai đọc
/// phải file ghi dở).
fn save_stk_overlay_state(raw: &StkOverlay) -> Result<(), String> {
    let path = stk_overlay_path();
    let text =
        serde_json::to_string_pretty(raw).map_err(|e| format!("Ghi overlay khung lỗi: {e}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Tạo thư mục overlay khung lỗi: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &text).map_err(|e| format!("Ghi overlay khung lỗi: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Ghi overlay khung lỗi: {e}"))?;
    Ok(())
}

/// Bản sao overlay hiện tại (để router lọc trùng trước khi tải).
pub fn stk_overlay_snapshot() -> StkOverlay {
    stk_overlay_state()
        .read()
        .map(|s| s.raw.clone())
        .unwrap_or_default()
}

fn stk_overlay_leaked_decoration(id: u32) -> Option<&'static StkDecoration> {
    stk_overlay_state()
        .read()
        .ok()?
        .leaked
        .iter()
        .find(|d| d.id == id)
}

fn stk_overlay_url(id: u32) -> Option<String> {
    stk_overlay_state()
        .read()
        .ok()?
        .urls
        .get(&id)
        .map(|u| u.to_string())
}

/// Hash + tên chuẩn hoá của MỌI khung đã có trong catalog tĩnh + 1
/// overlay cho trước (thuần, không đọc global — dùng được cả khi đang
/// giữ khóa ghi overlay; đọc global trong lúc giữ khóa ghi sẽ DEADLOCK
/// vì `RwLock` không tái nhập).
pub fn stk_known_frame_keys_for(
    base: &StkOverlay,
) -> (HashSet<String>, HashSet<String>) {
    let mut hashes: HashSet<String> = HashSet::new();
    let mut names: HashSet<String> = HashSet::new();
    for d in STK_CATALOG.iter() {
        if let Some(h) = getdis::frame_hash_of_file(d.file) {
            hashes.insert(h);
        }
        names.insert(getdis::normalize_frame_key(d.name));
        names.insert(getdis::normalize_frame_key(d.vi));
    }
    for d in STK_PREMIUM_CATALOG.iter() {
        if let Some(h) = getdis::frame_hash_of_file(d.file) {
            hashes.insert(h);
        }
        names.insert(getdis::normalize_frame_key(d.name));
        names.insert(getdis::normalize_frame_key(d.vi));
    }
    for f in &base.frames {
        if let Some(h) = getdis::frame_hash_of_file(&f.file) {
            hashes.insert(h);
        }
        names.insert(getdis::normalize_frame_key(&f.name));
        names.insert(getdis::normalize_frame_key(&f.vi));
    }
    (hashes, names)
}

/// Hash + tên chuẩn hoá của MỌI khung đã có (tĩnh + overlay hiện tại)
/// — router dùng để lọc khung elwey trùng trước khi tải.
pub fn stk_known_frame_keys() -> (HashSet<String>, HashSet<String>) {
    stk_known_frame_keys_for(&stk_overlay_snapshot())
}

/// Từ điển từ tiếng Anh → tiếng Việt cho tên khung Discord mới
/// (/get dis): dựng từ các cặp name→vi ĐÃ DỊCH trong catalog tĩnh
/// (168 khung gốc + 20 Premium; ~150 khung còn lại trong catalog
/// tĩnh cũng chưa dịch nên không lấy từ từ đó). Từ vay mượn giữ
/// nguyên dạng gốc (Neon, Cyber, Glitch, ... — đúng cách catalog
/// tĩnh dịch). Chỉ dùng để dịch tên KHUNG MỚI fetch về; không đổi
/// `name` (giữ tên gốc Discord).
static STK_VI_WORD_DICT: &[(&str, &str)] = &[
    // Màu sắc.
    ("black", "đen"),
    ("white", "trắng"),
    ("red", "đỏ"),
    ("purple", "tím"),
    ("crimson", "đỏ thắm"),
    ("pink", "hồng"),
    ("blue", "xanh dương"),
    ("green", "xanh lá"),
    ("yellow", "vàng"),
    ("orange", "cam"),
    ("gold", "vàng"),
    ("dark", "tối"),
    ("light", "ánh sáng"),
    ("midnight", "bóng đêm"),
    // Bầu trời / thiên nhiên.
    ("star", "sao"),
    ("stars", "sao"),
    ("starlight", "ánh sao"),
    ("stardust", "bụi sao"),
    ("moon", "trăng"),
    ("moonlight", "ánh trăng"),
    ("lunar", "mặt trăng"),
    ("sun", "mặt trời"),
    ("solar", "mặt trời"),
    ("sky", "bầu trời"),
    ("cloud", "mây"),
    ("clouds", "mây"),
    ("rain", "mưa"),
    ("snow", "tuyết"),
    ("ice", "băng"),
    ("fire", "lửa"),
    ("flame", "lửa"),
    ("flaming", "lửa"),
    ("water", "nước"),
    ("ocean", "biển"),
    ("sea", "biển"),
    ("wave", "sóng"),
    ("waves", "sóng"),
    ("lightning", "sấm sét"),
    ("storm", "bão"),
    ("forest", "rừng"),
    ("rainbow", "cầu vồng"),
    ("aurora", "cực quang"),
    ("borealis", "phương bắc"),
    ("void", "hư không"),
    ("hole", "hố"),
    ("universe", "vũ trụ"),
    ("orbit", "quỹ đạo"),
    ("flower", "hoa"),
    ("flowers", "hoa"),
    ("blossom", "hoa"),
    ("cherry", "anh đào"),
    ("sakura", "hoa anh đào"),
    ("pumpkin", "bí ngô"),
    ("pumpkins", "bí ngô"),
    ("gourd", "bầu bí"),
    ("gourds", "bầu bí"),
    ("summer", "mùa hè"),
    ("winter", "mùa đông"),
    ("autumn", "mùa thu"),
    ("spring", "mùa xuân"),
    ("night", "đêm"),
    ("hour", "giờ"),
    // Ma thuật / sinh vật huyền bí.
    ("magic", "ma thuật"),
    ("witch", "phù thủy"),
    ("witching", "phù thủy"),
    ("wizard", "pháp sư"),
    ("fairy", "tiên nữ"),
    ("potion", "thuốc"),
    ("portal", "cổng"),
    ("rune", "cổ tự"),
    ("runes", "cổ tự"),
    ("aura", "hào quang"),
    ("energy", "năng lượng"),
    ("spirit", "linh hồn"),
    ("spirits", "linh hồn"),
    ("soul", "hồn"),
    ("ghost", "ma"),
    ("ghosts", "bóng ma"),
    ("demon", "ác quỷ"),
    ("devil", "ác ma"),
    ("angel", "thiên thần"),
    ("dragon", "rồng"),
    ("phoenix", "phượng hoàng"),
    ("kitsune", "Kitsune"),
    ("hex", "Hex"),
    ("neon", "Neon"),
    ("cyber", "Cyber"),
    ("glitch", "Glitch"),
    ("hologram", "Hologram"),
    ("poison", "độc"),
    ("dust", "bụi"),
    ("glowing", "phát sáng"),
    ("dream", "giấc mơ"),
    ("monster", "quái vật"),
    // Động vật.
    ("cat", "mèo"),
    ("kitten", "mèo"),
    ("dog", "chó"),
    ("wolf", "sói"),
    ("bear", "gấu"),
    ("bunny", "thỏ"),
    ("rabbit", "thỏ"),
    ("frog", "ếch"),
    ("fox", "cáo"),
    ("leopard", "báo"),
    ("raccoon", "gấu trúc"),
    ("bat", "dơi"),
    ("bats", "dơi"),
    ("spider", "nhện"),
    ("snake", "rắn"),
    // Vật dụng / cơ thể.
    ("hat", "mũ"),
    ("crown", "vương miện"),
    ("helmet", "mũ"),
    ("hoodie", "mũ"),
    ("mask", "mặt nạ"),
    ("sword", "kiếm"),
    ("katana", "kiếm"),
    ("blade", "lưỡi kiếm"),
    ("arrow", "mũi tên"),
    ("ring", "nhẫn"),
    ("wing", "cánh"),
    ("wings", "cánh"),
    ("ear", "tai"),
    ("ears", "tai"),
    ("eye", "mắt"),
    ("eyes", "mắt"),
    ("eyed", "mắt"),
    ("starry", "sao"),
    ("horn", "sừng"),
    ("horns", "sừng"),
    ("heart", "trái tim"),
    ("hearts", "trái tim"),
    ("love", "tình yêu"),
    ("blood", "máu"),
    ("bone", "xương"),
    ("bones", "xương"),
    ("clock", "đồng hồ"),
    // Người / vai trò.
    ("king", "vua"),
    ("queen", "nữ hoàng"),
    ("prince", "hoàng tử"),
    ("princess", "công chúa"),
    ("astronaut", "phi hành gia"),
    // Đồ ăn.
    ("ramen", "Ramen"),
    ("sushi", "Sushi"),
    ("mochi", "Mochi"),
    ("donut", "Donut"),
    ("jelly", "thạch"),
    ("bowl", "tô"),
    ("roll", "cuộn"),
    ("bubble", "bong bóng"),
    ("bubbles", "bong bóng"),
    // Cảm xúc / tính chất.
    ("angry", "tức giận"),
    ("happy", "vui vẻ"),
    ("sad", "buồn"),
    ("shy", "ngại ngùng"),
    ("shocked", "giật mình"),
    ("surprised", "ngạc nhiên"),
    ("dismay", "hoang mang"),
    ("grinning", "cười"),
    // Động từ / khác.
    ("leaving", "lìa"),
    ("body", "xác"),
    ("bundle", "gói"),
    ("viper", "Viper"),
    ("malefic", "hắc ám"),
    ("lovestruck", "si tình"),
    ("bloodthirsty", "khát máu"),
    // Đợt 2b: từ rà thêm từ tên elwey (bundle/collection mới).
    ("blob", "bong bóng"),
    ("blobs", "bong bóng"),
    ("slime", "chất nhờn"),
    ("brown", "nâu"),
    ("dewdrop", "giọt sương"),
    ("bountiful", "phong phú"),
    ("harvest", "mùa gặt"),
    ("envelope", "phong bì"),
    ("envelopes", "phong bì"),
    ("zen", "thiền"),
    ("samurai", "võ sĩ"),
    ("study", "học"),
    ("session", "buổi"),
    ("girl", "cô gái"),
    ("laurel", "nguyệt quế"),
    ("wreath", "vòng hoa"),
    ("city", "thành phố"),
    ("wall", "tường"),
    ("walls", "tường"),
    ("next", "tiếp theo"),
    ("turn", "lượt"),
    ("button", "nút"),
    ("year", "năm"),
    ("defensive", "phòng thủ"),
    ("medallion", "mề đay"),
    ("lights", "đèn"),
    ("polar", "cực"),
    ("snowglobe", "quả cầu tuyết"),
    ("pine", "thông"),
    ("cinnamon", "quế"),
    ("ribbon", "ruy băng"),
    ("fan", "quạt"),
    ("industrial", "công nghiệp"),
    ("flux", "dòng chảy"),
    ("clown", "chú hề"),
    ("jester", "chú hề"),
    ("pirate", "cướp biển"),
    ("captain", "thuyền trưởng"),
    ("sailor", "thủy thủ"),
    ("knight", "hiệp sĩ"),
    ("warrior", "chiến binh"),
    ("soldier", "lính"),
    ("guard", "lính gác"),
    ("hunter", "thợ săn"),
    ("archer", "cung thủ"),
    ("assassin", "sát thủ"),
    ("ninja", "ninja"),
    ("ronin", "lãng khách"),
    ("shogun", "tướng quân"),
    ("emperor", "hoàng đế"),
    ("empress", "nữ hoàng"),
    ("duke", "công tước"),
    ("lord", "chúa tể"),
    ("lady", "quý bà"),
    ("sir", "ngài"),
    ("master", "bậc thầy"),
    ("teacher", "giáo viên"),
    ("student", "học sinh"),
    ("doctor", "bác sĩ"),
    ("nurse", "y tá"),
    ("chef", "đầu bếp"),
    ("baker", "thợ làm bánh"),
    ("farmer", "nông dân"),
    ("artist", "nghệ sĩ"),
    ("singer", "ca sĩ"),
    ("dancer", "vũ công"),
    ("actor", "diễn viên"),
    ("writer", "nhà văn"),
    ("poet", "nhà thơ"),
    // Đợt 2 (2026-12-03): vốn từ elwey.fr — tên khung mới /get dis
    // (bundle/collection mới) dịch được ngay lúc thêm, không chờ backfill.
    // Màu / sắc thái.
    ("cyan", "xanh lơ"), ("fuchsia", "hồng đậm"), ("violet", "tím"), ("azure", "xanh da trời"),
    ("scarlet", "đỏ tươi"), ("silver", "bạc"), ("bronze", "đồng"), ("teal", "xanh mòng két"),
    ("lavender", "oải hương"), ("emerald", "lục bảo"), ("ruby", "hồng ngọc"), ("sapphire", "lam ngọc"),
    ("amethyst", "thạch anh tím"), ("quartz", "thạch anh"), ("aquamarine", "xanh biển"),
    ("golden", "vàng kim"), ("ivory", "ngà"),
    // Thiên nhiên.
    ("mermaid", "nàng tiên cá"), ("mirage", "ảo ảnh"), ("twilight", "chạng vạng"), ("dusk", "hoàng hôn"),
    ("dawn", "bình minh"), ("meadow", "đồng cỏ"), ("garden", "vườn"), ("greenhouse", "nhà kính"),
    ("foliage", "tán lá"), ("leaf", "lá"), ("leaves", "lá"), ("tree", "cây"), ("rose", "hồng"),
    ("roses", "hồng"), ("lotus", "sen"), ("lily", "huệ"), ("sunflower", "hướng dương"),
    ("sunflowers", "hướng dương"), ("bloom", "nở hoa"), ("petal", "cánh hoa"), ("vine", "dây leo"),
    ("mushroom", "nấm"), ("fungi", "nấm"), ("terrarium", "bể cây cảnh"), ("thunder", "sấm"),
    ("wind", "gió"), ("breeze", "gió nhẹ"), ("frost", "sương giá"), ("lava", "dung nham"),
    ("ember", "than hồng"), ("smoke", "khói"), ("crystal", "pha lê"), ("diamond", "kim cương"),
    ("gem", "ngọc"), ("pearl", "ngọc trai"), ("pearls", "ngọc trai"), ("coral", "san hô"),
    ("marble", "cẩm thạch"), ("obsidian", "đá vỏ chai"), ("onyx", "mã não"), ("jade", "ngọc bích"),
    ("turquoise", "ngọc lam"), ("opal", "đá mắt mèo"), ("topaz", "hoàng ngọc"), ("garnet", "ngọc hồng lựu"),
    ("nightshade", "bóng đêm"), ("moonlit", "ánh trăng"), ("starlit", "ánh sao"), ("moonstone", "đá mặt trăng"),
    ("mountain", "núi"), ("hill", "đồi"), ("valley", "thung lũng"), ("desert", "sa mạc"),
    ("island", "đảo"), ("coast", "bờ biển"), ("beach", "bãi biển"), ("lake", "hồ"), ("river", "sông"),
    ("stream", "suối"), ("waterfall", "thác nước"), ("fountain", "đài phun nước"), ("cave", "hang động"),
    ("nest", "tổ"), ("web", "mạng nhện"), ("seed", "hạt giống"), ("sprout", "mầm"), ("root", "rễ"),
    ("branch", "cành"), ("wood", "gỗ"), ("stone", "đá"), ("rock", "đá"), ("cliff", "vách đá"),
    // Ma thuật / sinh vật huyền bí.
    ("tarot", "tarot"), ("spell", "bùa chú"), ("sorceress", "nữ phù thủy"), ("sorcerer", "phù thủy"),
    ("mage", "pháp sư"), ("alchemy", "giả kim"), ("alchemical", "giả kim"), ("arcane", "huyền bí"),
    ("arcanist", "pháp sư huyền bí"), ("eldritch", "kỳ dị"), ("mystical", "huyền bí"),
    ("enchanted", "được phù phép"), ("curse", "lời nguyền"), ("charm", "bùa"), ("charms", "bùa"),
    ("amulet", "bùa hộ mệnh"), ("wand", "đũa phép"), ("staff", "gậy phép"), ("orb", "quả cầu"),
    ("ball", "quả cầu"), ("unicorn", "kỳ lân"), ("elf", "tiên"), ("goblin", "yêu tinh"),
    ("vampire", "ma cà rồng"), ("zombie", "xác sống"), ("werewolf", "người sói"), ("kraken", "quái vật biển"),
    ("cerberus", "chó ba đầu"), ("hydra", "rắn nhiều đầu"), ("minotaur", "người đầu bò"),
    ("centaur", "nhân mã"), ("valkyrie", "nữ chiến binh"), ("titan", "người khổng lồ"),
    ("golem", "người đá"), ("elemental", "nguyên tố"), ("sprite", "tinh linh"), ("sprites", "tinh linh"),
    ("pixie", "tiên nhỏ"), ("imp", "tiểu quỷ"), ("reaper", "tử thần"), ("wraith", "bóng ma"),
    ("specter", "bóng ma"), ("phantom", "bóng ma"), ("banshee", "nữ quỷ"), ("ghoul", "quỷ ăn thịt"),
    ("skeleton", "bộ xương"), ("skull", "đầu lâu"), ("mummy", "xác ướp"), ("shade", "bóng tối"),
    ("shadow", "bóng tối"), ("abyss", "vực thẳm"), ("inferno", "địa ngục lửa"), ("celestial", "thiên thể"),
    ("cosmic", "vũ trụ"), ("galactic", "thiên hà"), ("stellar", "sao"), ("infinite", "vô hạn"),
    ("eternal", "vĩnh cửu"), ("endless", "vô tận"), ("immortal", "bất tử"), ("royal", "hoàng gia"),
    ("noble", "quý tộc"), ("majestic", "uy nghi"), ("grand", "hoành tráng"), ("elegant", "thanh lịch"),
    ("sacred", "thiêng liêng"), ("holy", "thánh thiện"), ("divine", "thần thánh"), ("cursed", "bị nguyền rủa"),
    ("blessed", "được ban phước"), ("legendary", "huyền thoại"), ("mythical", "thần thoại"),
    ("magical", "ma thuật"), ("epic", "sử thi"), ("ancient", "cổ xưa"), ("futuristic", "tương lai"),
    ("retro", "cổ điển"), ("vintage", "cổ điển"), ("classic", "kinh điển"),
    // Động vật.
    ("whale", "cá voi"), ("whales", "cá voi"), ("shark", "cá mập"), ("dolphin", "cá heo"),
    ("octopus", "bạch tuộc"), ("turtle", "rùa"), ("penguin", "chim cánh cụt"), ("owl", "cú"),
    ("owlbear", "gấu cú"), ("eagle", "đại bàng"), ("hawk", "diều hâu"), ("raven", "quạ"),
    ("crow", "quạ"), ("dove", "bồ câu"), ("duck", "vịt"), ("goose", "ngỗng"), ("swan", "thiên nga"),
    ("peacock", "công"), ("flamingo", "hồng hạc"), ("lizard", "thằn lằn"), ("toad", "cóc"),
    ("snail", "ốc sên"), ("bee", "ong"), ("butterfly", "bướm"), ("moth", "bướm đêm"),
    ("moths", "bướm đêm"), ("ant", "kiến"), ("firefly", "đom đóm"), ("fireflies", "đom đóm"),
    ("dragonfly", "chuồn chuồn"), ("crab", "cua"), ("lobster", "tôm hùm"), ("shrimp", "tôm"),
    ("jellyfish", "sứa"), ("seahorse", "cá ngựa"), ("horse", "ngựa"), ("deer", "hươu"),
    ("elk", "nai sừng tấm"), ("reindeer", "tuần lộc"), ("lion", "sư tử"), ("tiger", "hổ"),
    ("jaguar", "báo đốm"), ("cheetah", "báo săn"), ("panther", "báo đen"), ("panda", "gấu trúc"),
    ("koala", "gấu túi"), ("monkey", "khỉ"), ("gorilla", "khỉ đột"), ("elephant", "voi"),
    ("giraffe", "hươu cao cổ"), ("zebra", "ngựa vằn"), ("kangaroo", "kangaroo"), ("mouse", "chuột"),
    ("hamster", "chuột hamster"), ("squirrel", "sóc"), ("otter", "rái cá"), ("beaver", "hải ly"),
    ("seal", "hải cẩu"), ("cow", "bò"), ("bull", "bò đực"), ("pig", "lợn"), ("sheep", "cừu"),
    ("lamb", "cừu non"), ("goat", "dê"), ("chicken", "gà"), ("rooster", "gà trống"),
    ("chick", "gà con"), ("falcon", "chim ưng"), ("sparrow", "chim sẻ"), ("ladybug", "bọ rùa"),
    // Vật dụng.
    ("shield", "khiên"), ("armor", "giáp"), ("tiara", "vương miện"), ("scepter", "quyền trượng"),
    ("throne", "ngai vàng"), ("castle", "lâu đài"), ("tower", "tháp"), ("bridge", "cầu"),
    ("gate", "cổng"), ("key", "chìa khóa"), ("lock", "ổ khóa"), ("chest", "rương"),
    ("treasure", "kho báu"), ("coin", "đồng xu"), ("coins", "đồng xu"), ("jewel", "bảo thạch"),
    ("necklace", "dây chuyền"), ("bracelet", "vòng tay"), ("lantern", "đèn lồng"), ("candle", "nến"),
    ("torch", "đuốc"), ("lamp", "đèn"), ("mirror", "gương"), ("watch", "đồng hồ"),
    ("hourglass", "đồng hồ cát"), ("compass", "la bàn"), ("map", "bản đồ"), ("book", "sách"),
    ("scroll", "cuộn giấy"), ("camera", "máy ảnh"), ("phone", "điện thoại"), ("computer", "máy tính"),
    ("keyboard", "bàn phím"), ("monitor", "màn hình"), ("screen", "màn hình"), ("speaker", "loa"),
    ("headphone", "tai nghe"), ("headphones", "tai nghe"), ("headset", "tai nghe"), ("microphone", "micro"),
    ("guitar", "đàn guitar"), ("piano", "đàn piano"), ("violin", "đàn violin"), ("drum", "trống"),
    ("trumpet", "kèn trumpet"), ("flute", "sáo"), ("harp", "đàn hạc"), ("bell", "chuông"),
    ("bow", "cung"), ("dagger", "dao găm"), ("axe", "rìu"), ("hammer", "búa"), ("spear", "giáo"),
    ("whip", "roi"), ("chain", "xích"), ("rope", "dây thừng"), ("net", "lưới"), ("trap", "bẫy"),
    ("bomb", "bom"), ("rocket", "tên lửa"), ("cannon", "đại bác"), ("gun", "súng"),
    ("rifle", "súng trường"), ("pistol", "súng ngắn"), ("claw", "móng vuốt"), ("fang", "răng nanh"),
    ("feather", "lông vũ"), ("tail", "đuôi"), ("antler", "gạc"), ("paw", "chân"),
    ("finger", "ngón tay"), ("fist", "nắm đấm"), ("tooth", "răng"), ("teeth", "răng"),
    ("tongue", "lưỡi"), ("hair", "tóc"), ("beard", "râu"), ("smile", "nụ cười"),
    ("tear", "nước mắt"), ("tears", "nước mắt"), ("sweat", "mồ hôi"),
    // Đồ ăn / uống.
    ("bread", "bánh mì"), ("cake", "bánh"), ("cookie", "bánh quy"), ("cupcake", "bánh cupcake"),
    ("muffin", "bánh muffin"), ("pie", "bánh"), ("pizza", "pizza"), ("burger", "bánh mì kẹp"),
    ("sandwich", "bánh sandwich"), ("taco", "bánh taco"), ("noodles", "mì"), ("pasta", "mì Ý"),
    ("rice", "cơm"), ("soup", "súp"), ("salad", "salad"), ("cheese", "phô mai"), ("milk", "sữa"),
    ("coffee", "cà phê"), ("tea", "trà"), ("juice", "nước ép"), ("soda", "nước ngọt"),
    ("beer", "bia"), ("wine", "rượu vang"), ("smoothie", "sinh tố"), ("milkshake", "sữa lắc"),
    ("cream", "kem"), ("candy", "kẹo"), ("chocolate", "sô cô la"), ("honey", "mật ong"),
    ("sugar", "đường"), ("salt", "muối"), ("pepper", "tiêu"), ("spice", "gia vị"), ("herb", "thảo mộc"),
    ("fruit", "trái cây"), ("apple", "táo"), ("banana", "chuối"), ("lemon", "chanh"),
    ("lime", "chanh xanh"), ("grape", "nho"), ("strawberry", "dâu tây"), ("blueberry", "việt quất"),
    ("raspberry", "mâm xôi"), ("peach", "đào"), ("pear", "lê"), ("plum", "mận"), ("mango", "xoài"),
    ("pineapple", "dứa"), ("coconut", "dừa"), ("watermelon", "dưa hấu"), ("melon", "dưa"),
    ("kiwi", "kiwi"), ("nut", "hạt"), ("almond", "hạnh nhân"), ("peanut", "đậu phộng"),
    ("corn", "ngô"), ("potato", "khoai tây"), ("carrot", "cà rốt"), ("tomato", "cà chua"),
    ("onion", "hành"), ("garlic", "tỏi"), ("ginger", "gừng"), ("cucumber", "dưa chuột"),
    ("egg", "trứng"), ("meat", "thịt"), ("beef", "thịt bò"), ("pork", "thịt lợn"),
    ("fish", "cá"), ("oyster", "hàu"),
    // Cảm xúc / tính chất.
    ("cute", "dễ thương"), ("adorable", "đáng yêu"), ("lovely", "đáng yêu"), ("beautiful", "xinh đẹp"),
    ("pretty", "xinh xắn"), ("gorgeous", "lộng lẫy"), ("charming", "quyến rũ"), ("sweet", "ngọt ngào"),
    ("silly", "ngớ ngẩn"), ("funny", "hài hước"), ("crazy", "điên rồ"), ("wild", "hoang dã"),
    ("brave", "dũng cảm"), ("strong", "mạnh mẽ"), ("mighty", "hùng mạnh"), ("powerful", "quyền năng"),
    ("gentle", "dịu dàng"), ("kind", "tốt bụng"), ("friendly", "thân thiện"), ("cheerful", "vui vẻ"),
    ("joyful", "vui sướng"), ("blissful", "hạnh phúc"), ("peaceful", "yên bình"), ("calm", "bình tĩnh"),
    ("serene", "thanh thản"), ("quiet", "yên lặng"), ("loud", "ồn ào"), ("sleepy", "buồn ngủ"),
    ("tired", "mệt mỏi"), ("lazy", "lười biếng"), ("energetic", "tràn đầy năng lượng"), ("chill", "thư giãn"),
    ("cozy", "ấm cúng"), ("comfy", "thoải mái"), ("warm", "ấm áp"), ("cold", "lạnh"), ("hot", "nóng"),
    ("cool", "mát mẻ"), ("fresh", "tươi mới"), ("new", "mới"), ("old", "cũ"), ("modern", "hiện đại"),
    ("shiny", "sáng bóng"), ("sparkling", "lấp lánh"), ("glittering", "lấp lánh"), ("shimmering", "óng ánh"),
    ("radiant", "rạng rỡ"), ("bright", "sáng"), ("brilliant", "rực rỡ"), ("vivid", "sống động"),
    ("colorful", "nhiều màu"), ("pastel", "màu phấn"), ("electric", "điện"),
    ("smiling", "đang cười"), ("laughing", "đang cười"), ("crying", "đang khóc"), ("sleeping", "đang ngủ"),
    ("dreaming", "đang mơ"), ("flying", "đang bay"), ("swimming", "đang bơi"), ("running", "đang chạy"),
    ("jumping", "đang nhảy"), ("dancing", "đang nhảy"), ("singing", "đang hát"), ("playing", "đang chơi"),
    ("gaming", "đang chơi game"), ("reading", "đang đọc"), ("writing", "đang viết"), ("drawing", "đang vẽ"),
    ("painting", "đang vẽ"), ("cooking", "đang nấu ăn"), ("fishing", "đang câu cá"), ("hunting", "đang săn"),
    ("fighting", "đang chiến đấu"), ("traveling", "đang du lịch"), ("exploring", "đang khám phá"),
    ("wandering", "đang lang thang"), ("drifting", "đang trôi"), ("floating", "đang nổi"),
    ("diving", "đang lặn"), ("surfing", "đang lướt sóng"), ("skiing", "đang trượt tuyết"),
    ("skating", "đang trượt băng"), ("cycling", "đang đạp xe"), ("driving", "đang lái xe"),
    ("racing", "đang đua"), ("chasing", "đang đuổi theo"), ("waiting", "đang chờ"), ("watching", "đang xem"),
    ("listening", "đang nghe"), ("talking", "đang nói"), ("whispering", "đang thì thầm"),
    ("shouting", "đang hét"), ("cheering", "đang cổ vũ"), ("celebrating", "đang ăn mừng"),
    ("relaxing", "đang thư giãn"), ("meditating", "đang thiền"), ("wishing", "đang ước"),
    ("loving", "đang yêu"), ("missing", "đang nhớ"), ("thinking", "đang suy nghĩ"),
    ("creating", "đang tạo ra"), ("building", "đang xây dựng"), ("making", "đang làm"),
    ("eating", "đang ăn"), ("drinking", "đang uống"), ("hiding", "đang trốn"), ("seeking", "đang tìm"),
    ("battling", "đang chiến đấu"), ("gardening", "đang làm vườn"), ("baking", "đang nướng bánh"),
    ("cleaning", "đang dọn dẹp"), ("shopping", "đang mua sắm"), ("studying", "đang học"),
    ("learning", "đang học"), ("teaching", "đang dạy"), ("adventuring", "đang phiêu lưu"),
    ("roaming", "đang lang thang"), ("soaring", "đang bay cao"), ("climbing", "đang leo"),
    ("escaping", "đang trốn thoát"), ("screaming", "đang hét"), ("partying", "đang tiệc tùng"),
    ("praying", "đang cầu nguyện"), ("hoping", "đang hy vọng"), ("hating", "đang ghét"),
    ("remembering", "đang nhớ lại"), ("forgetting", "đang quên"), ("wondering", "đang tự hỏi"),
    ("imagining", "đang tưởng tượng"), ("crafting", "đang chế tạo"), ("tasting", "đang nếm"),
    ("smelling", "đang ngửi"), ("touching", "đang chạm"), ("feeling", "đang cảm nhận"),
    ("seeing", "đang nhìn"), ("hearing", "đang nghe"), ("speaking", "đang nói"),
    ("counting", "đang đếm"), ("cutting", "đang cắt"), ("sewing", "đang may"), ("knitting", "đang đan"),
    ("weaving", "đang dệt"), ("spinning", "đang quay"), ("twirling", "đang xoay"),
    // Khác (kích thước / hình dạng / đồ dùng).
    ("base", "gốc"), ("mini", "nhỏ"), ("tiny", "nhỏ xíu"), ("little", "nhỏ"), ("big", "lớn"),
    ("giant", "khổng lồ"), ("huge", "khổng lồ"), ("small", "nhỏ"), ("large", "lớn"),
    ("long", "dài"), ("short", "ngắn"), ("tall", "cao"), ("wide", "rộng"), ("narrow", "hẹp"),
    ("thick", "dày"), ("thin", "mỏng"), ("heavy", "nặng"), ("hard", "cứng"), ("soft", "mềm"),
    ("smooth", "mịn"), ("rough", "thô"), ("sharp", "sắc"), ("round", "tròn"), ("square", "vuông"),
    ("triangle", "tam giác"), ("circle", "vòng tròn"), ("cross", "thập tự"),
    // "jack"→"bồi" đã gỡ 2026-12-03: "Jack" trong tên khung luôn
    // là tên riêng (Jack Skellington), dịch thành "bồi" là sai.
    ("joker", "joker"), ("deck", "bộ bài"), ("card", "lá bài"), ("dice", "xúc xắc"),
    ("chess", "cờ vua"), ("puzzle", "câu đố"), ("maze", "mê cung"), ("labyrinth", "mê cung"),
    ("door", "cửa"), ("window", "cửa sổ"), ("stairs", "cầu thang"), ("ladder", "thang"),
    ("tunnel", "đường hầm"), ("den", "hang"), ("hive", "tổ ong"), ("cocoon", "kén"),
    ("blanket", "chăn"), ("pillow", "gối"), ("bed", "giường"), ("chair", "ghế"), ("table", "bàn"),
    ("desk", "bàn làm việc"), ("sofa", "ghế sofa"), ("shelf", "kệ"), ("cabinet", "tủ"),
    ("drawer", "ngăn kéo"), ("closet", "tủ quần áo"), ("rug", "thảm"), ("carpet", "thảm"),
    ("towel", "khăn tắm"), ("soap", "xà phòng"), ("shampoo", "dầu gội"), ("toothbrush", "bàn chải"),
    ("scissors", "kéo"), ("knife", "dao"), ("fork", "nĩa"), ("spoon", "thìa"), ("plate", "đĩa"),
    ("cup", "cốc"), ("glass", "ly"), ("mug", "cốc"), ("bottle", "chai"), ("jar", "lọ"),
    ("can", "lon"), ("box", "hộp"), ("bag", "túi"), ("backpack", "ba lô"), ("suitcase", "vali"),
    ("wallet", "ví"), ("purse", "túi xách"), ("cap", "mũ lưỡi trai"), ("beanie", "mũ len"),
    ("hood", "mũ trùm"), ("scarf", "khăn quàng"), ("glove", "găng tay"), ("gloves", "găng tay"),
    ("sock", "tất"), ("socks", "tất"), ("shoe", "giày"), ("shoes", "giày"), ("boot", "ủng"),
    ("boots", "ủng"), ("sandal", "dép"), ("slipper", "dép đi trong nhà"), ("sneaker", "giày thể thao"),
    ("heel", "giày cao gót"), ("dress", "váy"), ("skirt", "váy"), ("shirt", "áo"), ("pants", "quần"),
    ("jeans", "quần jeans"), ("shorts", "quần đùi"), ("jacket", "áo khoác"), ("coat", "áo khoác"),
    ("sweater", "áo len"), ("tshirt", "áo phông"), ("blouse", "áo cánh"), ("suit", "bộ vest"),
    ("tie", "cà vạt"), ("belt", "thắt lưng"), ("glasses", "kính"), ("sunglasses", "kính râm"),
    ("umbrella", "ô"), ("raincoat", "áo mưa"), ("swimsuit", "đồ bơi"), ("bikini", "bikini"),
    ("pajamas", "đồ ngủ"), ("robe", "áo choàng"), ("apron", "tạp dề"), ("uniform", "đồng phục"),
    ("costume", "trang phục"), ("outfit", "trang phục"), ("fashion", "thời trang"), ("style", "phong cách"),
    ("trend", "xu hướng"), ("chic", "sang trọng"), ("glamorous", "quyến rũ"), ("fabulous", "tuyệt vời"),
    ("amazing", "tuyệt vời"), ("awesome", "tuyệt vời"), ("wonderful", "tuyệt vời"),
    ("fantastic", "tuyệt vời"), ("incredible", "không thể tin được"), ("spectacular", "ngoạn mục"),
    ("marvelous", "tuyệt vời"), ("magnificent", "tráng lệ"), ("splendid", "lộng lẫy"),
    ("glorious", "vinh quang"), ("victorious", "chiến thắng"), ("triumphant", "khải hoàn"),
    ("heroic", "anh hùng"), ("valiant", "dũng cảm"), ("fearless", "không sợ hãi"),
    ("courageous", "can đảm"), ("daring", "táo bạo"), ("adventurous", "phiêu lưu"), ("bold", "táo bạo"),
    ("confident", "tự tin"), ("proud", "tự hào"), ("humble", "khiêm tốn"), ("modest", "khiêm tốn"),
    ("timid", "rụt rè"), ("nervous", "lo lắng"), ("anxious", "lo âu"), ("worried", "lo lắng"),
    ("scared", "sợ hãi"), ("afraid", "sợ hãi"), ("terrified", "kinh hãi"), ("horrified", "kinh hoàng"),
    ("amazed", "ngạc nhiên"), ("astonished", "kinh ngạc"), ("stunned", "choáng váng"),
    ("confused", "bối rối"), ("puzzled", "bối rối"), ("curious", "tò mò"), ("interested", "quan tâm"),
    ("excited", "hào hứng"), ("thrilled", "phấn khích"), ("delighted", "vui mừng"), ("pleased", "hài lòng"),
    ("satisfied", "hài lòng"), ("content", "hài lòng"), ("grateful", "biết ơn"), ("thankful", "biết ơn"),
    ("lucky", "may mắn"), ("fortunate", "may mắn"), ("unlucky", "không may"), ("doomed", "bị nguyền rủa"),
    ("fated", "định mệnh"), ("destined", "định mệnh"), ("chosen", "được chọn"), ("special", "đặc biệt"),
    ("unique", "độc nhất"), ("rare", "hiếm"), ("precious", "quý giá"), ("valuable", "có giá trị"),
    ("priceless", "vô giá"), ("treasured", "được trân trọng"), ("beloved", "được yêu thương"),
    ("adored", "được yêu mến"), ("cherished", "được trân trọng"), ("favored", "được ưu ái"),
    ("popular", "nổi tiếng"), ("famous", "nổi tiếng"), ("renowned", "nổi tiếng"),
    ("celebrated", "được tôn vinh"), ("honored", "được tôn vinh"), ("respected", "được tôn trọng"),
    ("admired", "được ngưỡng mộ"), ("loved", "được yêu"), ("hated", "bị ghét"), ("feared", "bị sợ hãi"),
    ("envied", "bị ghen tị"), ("desired", "được khao khát"), ("wanted", "được mong muốn"),
    ("needed", "cần thiết"), ("essential", "thiết yếu"), ("important", "quan trọng"),
    ("crucial", "quan trọng"), ("vital", "quan trọng"), ("critical", "nghiêm trọng"),
    ("urgent", "khẩn cấp"), ("dangerous", "nguy hiểm"), ("safe", "an toàn"), ("secure", "an toàn"),
    ("protected", "được bảo vệ"), ("guarded", "được canh gác"), ("defended", "được bảo vệ"),
    ("shielded", "được che chắn"), ("armored", "được bọc giáp"), ("fortified", "được củng cố"),
    ("reinforced", "được tăng cường"), ("strengthened", "được tăng cường"), ("empowered", "được trao quyền"),
    ("hexed", "bị yểm bùa"), ("bewitched", "bị bỏ bùa"), ("charmed", "bị mê hoặc"),
    ("spellbound", "bị mê hoặc"), ("mesmerized", "bị mê hoặc"), ("hypnotized", "bị thôi miên"),
    ("entranced", "bị mê hoặc"), ("captivated", "bị quyến rũ"), ("fascinated", "bị mê hoặc"),
    ("intrigued", "bị hấp dẫn"), ("enthralled", "bị mê hoặc"),
];

/// Từ nối/giới từ bỏ qua khi dịch từng từ (không cần dịch, không
/// tính là "từ chưa biết").
const STK_VI_STOPWORDS: &[&str] = &[
    "in", "of", "the", "a", "an", "for", "with", "and", "to", "on", "at", "by", "from",
];

/// Bỏ hậu tố "(...)" ở cuối tên (vd "(Base)", "(Blue)") để so tên
/// tĩnh khi tên fetch về không kèm hậu tố.
fn stk_strip_paren_suffix(name: &str) -> &str {
    let mut s = name.trim();
    while s.ends_with(')') {
        let Some(open) = s.rfind('(') else {
            break;
        };
        s = s[..open].trim_end();
    }
    s
}

/// Dịch tên khung Discord mới sang tiếng Việt (cho `vi` của khung
/// /get dis):
/// 1. Trùng y hệt tên tĩnh (không phân biệt hoa/thường, có/không
///    hậu tố "(...)" như "(Base)") → lấy `vi` tĩnh nguyên văn
///    (bản dịch tự do của catalog, vd "Radiating Energy" →
///    "Hào quang tím").
/// 2. Mọi từ nội dung đều có trong từ điển → dịch từng từ rồi
///    ĐẢO thứ tự (tiếng Việt đặt từ chính trước: "Midnight Witch
///    Hat" → "Mũ phù thủy bóng đêm"), viết hoa chữ đầu.
/// 3. Còn từ chưa biết (tên riêng, nhân vật, ...) → dịch từng
///    phần: từ nào biết thì dịch, từ chưa biết giữ nguyên văn
///    (đợt 2 2026-12-03 — trước đây bước này trả nguyên tên Anh
///    dài, là lỗi user báo 18:46 "khung mới thêm vẫn tên dài như
///    cũ"). Thứ tự đảo/không đảo theo quy tắc ở
///    `stk_translate_segment`: đảo khi đầu + cuối đều dịch được
///    ("Mermaid Mirage" → "Ảo ảnh Nàng tiên cá"), khi cuối là
///    tên riêng viết hoa ("Mad Moxxi" → "Moxxi điên"), hoặc khi
///    chỉ có đúng 1 từ chưa biết đứng đầu ("Zqxj Witch Hat" →
///    "Mũ phù thủy Zqxj"); còn lại giữ nguyên thứ tự ("Yuji
///    Itadori Bundle" → "Gói Yuji Itadori", "Cozy Post-It" →
///    "Ấm cúng Post It"); hậu tố "(...)" dịch riêng từng cụm.
///    Tên đã là tiếng Việt (có dấu) thì trả y nguyên (lũy đẳng).
/// Lũy đẳng: dịch tên đã là tiếng Việt thì trả y nguyên (từ Việt
/// không có trong từ điển Anh → rơi về bước 3).
pub fn stk_translate_frame_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return String::new();
    }
    // Tên đã là tiếng Việt (chữ có dấu, vd "Mũ phù thủy bóng đêm")
    // → y nguyên, không dịch lại (giữ lũy đẳng cho merge/backfill
    // gọi lại trên `vi` đã dịch).
    if name.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return name.to_string();
    }
    // Bước 1 — trùng tên tĩnh (cả khi bỏ hậu tố "(...)").
    // Lượt 1 khớp đủ tên trước (để "Dark Moon (Blood Moon)" ra
    // "Trăng Máu" chứ không khớp nhầm "Dark Moon (Base)"); lượt 2
    // mới bỏ hậu tố ("Dark Moon" → "Trăng Tối").
    let key = getdis::normalize_frame_key(name);
    let key_stripped = getdis::normalize_frame_key(stk_strip_paren_suffix(name));
    for d in STK_CATALOG.iter().chain(STK_PREMIUM_CATALOG.iter()) {
        if getdis::normalize_frame_key(d.name) == key {
            return d.vi.to_string();
        }
    }
    // Lượt 2 CHỈ khi tên nhập không có hậu tố "(...)" ("Dark Moon"
    // → "Trăng Tối"). Tên đã có hậu tố ("Jack Skellington (Base)")
    // không được khớp sang biến thể khác ("Jack Skellington (Bones)"
    // → "Jack Xương Khô"); để bước 3 dịch riêng từng cụm.
    if key == key_stripped {
        for d in STK_CATALOG.iter().chain(STK_PREMIUM_CATALOG.iter()) {
            let dk_stripped = getdis::normalize_frame_key(stk_strip_paren_suffix(d.name));
            if dk_stripped == key {
                return d.vi.to_string();
            }
        }
    }
    // Tên có hậu tố "(...)" → sang bước 3 (dịch riêng từng cụm,
    // giữ cấu trúc ngoặc; bước 2 đảo toàn bộ sẽ làm mất ngoặc).
    if name.contains('(') {
        return stk_translate_partial(name).unwrap_or_else(|| name.to_string());
    }
    // Bước 2 — dịch từng từ (bỏ từ nối + mảnh 1 ký tự như "'s").
    let tokens: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2 && !STK_VI_STOPWORDS.contains(w))
        .map(|w| w.to_string())
        .collect();
    if tokens.is_empty() {
        return name.to_string();
    }
    let mut translated: Vec<&str> = Vec::with_capacity(tokens.len());
    for t in &tokens {
        let Some((_, vi)) = STK_VI_WORD_DICT.iter().find(|(en, _)| en == t) else {
            // Bước 3 — dịch từng phần (từ chưa biết giữ nguyên văn).
            return stk_translate_partial(name).unwrap_or_else(|| name.to_string());
        };
        translated.push(vi);
    }
    // Đảo thứ tự cụm từ (từ chính tiếng Việt đứng trước).
    translated.reverse();
    let joined = translated.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => joined,
    }
}

/// Dịch từng phần tên khung (bước 3): tách hậu tố "(...)" ở cuối
/// rồi dịch riêng từng cụm; cụm nào không có từ nào dịch được thì
/// giữ nguyên cụm đó. Trả None khi toàn bộ tên không dịch được
/// từ nào (vd "Zqxj Wobble").
fn stk_translate_partial(name: &str) -> Option<String> {
    // Tách các hậu tố "(...)" ở cuối (có thể nhiều cụm).
    let mut base = name.trim();
    let mut suffixes: Vec<&str> = Vec::new();
    while base.ends_with(')') {
        let Some(open) = base.rfind('(') else {
            break;
        };
        suffixes.push(base[open + 1..base.len() - 1].trim());
        base = base[..open].trim_end();
    }
    suffixes.reverse();
    // Cụm gốc không dịch được từ nào thì giữ nguyên văn, vẫn dịch
    // hậu tố (vd "Jack Skellington (Base)" → "Jack Skellington (Gốc)").
    let mut any = false;
    let base_t = match stk_translate_segment(base) {
        Some(t) => {
            any = true;
            t
        }
        None => base.to_string(),
    };
    let mut parts: Vec<String> = vec![base_t];
    for s in suffixes {
        match stk_translate_segment(s) {
            Some(t) => {
                any = true;
                parts.push(format!("({t})"));
            }
            None => parts.push(format!("({s})")),
        }
    }
    if !any {
        return None;
    }
    let joined = parts.join(" ");
    let mut chars = joined.chars();
    Some(match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => joined,
    })
}

/// Dịch 1 cụm từ (không hậu tố): từ nào có trong từ điển thì dịch,
/// từ chưa biết giữ nguyên văn; số/mã (chứa chữ số, vd "2K26")
/// giữ nguyên; bỏ từ nối + mảnh 1 ký tự (vd "'s").
/// Thứ tự: đảo khi (a) từ đầu + từ cuối đều dịch được và không có
/// mã số ("Crystal Ball" → "Quả cầu pha lê", "Mermaid Mirage" →
/// "Ảo ảnh Nàng tiên cá"); (b) từ đầu dịch được và
/// từ cuối là tên riêng viết hoa ("Mad Moxxi" → "Moxxi điên");
/// (c) chỉ có đúng 1 từ chưa biết đứng đầu ("Zqxj Witch Hat" →
/// "Mũ phù thủy Zqxj", "Koi Fish Bundle" → "Gói Cá Koi"). Còn
/// lại giữ nguyên thứ tự ("Yuji Itadori Bundle" → "Gói Yuji
/// Itadori", "Cozy Post-It" → "Ấm cúng Post It"); "Gói" (từ
/// "Bundle") luôn đưa lên đầu khi chưa ở đầu. Trả None khi không
/// dịch được từ nào.
fn stk_translate_segment(seg: &str) -> Option<String> {
    // Tách từ, giữ nguyên cách viết gốc để tên riêng không mất hoa.
    let raw_tokens: Vec<&str> = seg
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2 || w.chars().any(|c| c.is_ascii_digit()))
        .filter(|w| !STK_VI_STOPWORDS.contains(&w.to_lowercase().as_str()))
        .collect();
    if raw_tokens.is_empty() {
        return None;
    }
    let mut translated: Vec<String> = Vec::with_capacity(raw_tokens.len());
    let mut known: Vec<bool> = Vec::with_capacity(raw_tokens.len());
    let mut any_known = false;
    for tok in &raw_tokens {
        let key = tok.to_lowercase();
        if let Some((_, vi)) = STK_VI_WORD_DICT.iter().find(|(en, _)| *en == key) {
            any_known = true;
            known.push(true);
            translated.push(vi.to_string());
        } else {
            known.push(false);
            translated.push((*tok).to_string());
        }
    }
    if !any_known {
        return None;
    }
    let n = raw_tokens.len();
    let first_known = known[0];
    let last_known = known[n - 1];
    let has_digit = raw_tokens.iter().any(|t| t.chars().any(|c| c.is_ascii_digit()));
    let leading_unknown = known.iter().take_while(|k| !**k).count();
    let trailing_unknown = known.iter().rev().take_while(|k| !**k).count();
    let last_capitalized = raw_tokens[n - 1]
        .chars()
        .next()
        .map(|c| c.is_uppercase())
        .unwrap_or(false);
    // (a) đầu + cuối đều biết, không mã số; (b) đầu biết + cuối là
    // tên riêng viết hoa; (c) chỉ 1 từ chưa biết đứng đầu.
    let reverse = (first_known && last_known && !has_digit)
        || (first_known && trailing_unknown == 1 && last_capitalized)
        || (!first_known && leading_unknown == 1);
    if reverse {
        translated.reverse();
    }
    // "Bundle" → "gói" luôn đứng đầu (khi đảo rồi thì đã ở đầu).
    // So sánh không phân biệt hoa/thường: từ điển ghi "gói" chữ
    // thường, so "Gói" thì không bao giờ khớp ("Yuji Itadori
    // Bundle" ra "Yuji Itadori gói" — bug đợt 2, fix 2026-12-03).
    if let Some(pos) = translated
        .iter()
        .position(|s| s.eq_ignore_ascii_case("gói"))
    {
        if pos != 0 {
            let goi = translated.remove(pos);
            translated.insert(0, goi);
        }
    }
    Some(translated.join(" "))
}

/// Gộp khung mới vào overlay (thuần, không IO — test được): lọc trùng
/// catalog tĩnh + Premium + overlay cũ (theo hash và tên chuẩn hoá),
/// gán id mới liên tiếp từ 221 trở đi, tạo mục mới khi `category_id == 0`
/// (gom chung 1 mục mới cho các khung cùng tên collection; mục mới
/// cùng tên đã có từ lần trước thì dùng lại, không tạo trùng).
/// Tên file khung mới LUÔN về mẫu chuẩn `{id}_a_{hash}.png`
/// (xem `getdis::stk_overlay_file_name`) — router chỉ truyền tên tạm
/// `a_{hash}.png` vì lúc tải chưa biết id; id gán ở đây mới là
/// thứ tự thật nên tên file phải theo id này.
pub fn merge_stk_overlay_frames(
    base: &StkOverlay,
    frames: Vec<NewStkFrame>,
) -> (StkOverlay, StkOverlayAddResult) {
    // Tính khóa trùng từ `base` truyền vào (thuần, không đọc global —
    // hàm này chạy cả khi đang giữ khóa ghi overlay).
    let (mut known_hashes, mut known_names) = stk_known_frame_keys_for(base);
    let mut out = base.clone();
    let mut next_id = out
        .frames
        .iter()
        .map(|f| f.id)
        .max()
        .unwrap_or(STK_PREMIUM_LAST_ID)
        .max(STK_PREMIUM_LAST_ID)
        + 1;
    let mut next_cat = out
        .categories
        .iter()
        .map(|c| c.id)
        .max()
        .unwrap_or(11)
        .max(11)
        + 1;
    let mut result = StkOverlayAddResult::default();
    for nf in frames {
        if known_hashes.contains(&nf.hash)
            || known_names.contains(&getdis::normalize_frame_key(&nf.name))
        {
            result.skipped += 1;
            continue;
        }
        let category_id = if (1..=11).contains(&nf.category_id) {
            nf.category_id
        } else {
            let name = if nf.new_category_name.trim().is_empty() {
                "Khung Mới".to_string()
            } else {
                nf.new_category_name.clone()
            };
            let name_key = getdis::normalize_frame_key(&name);
            if let Some(existing) = out
                .categories
                .iter()
                .find(|c| getdis::normalize_frame_key(&c.name) == name_key)
            {
                existing.id
            } else {
                let id = next_cat;
                next_cat += 1;
                let cat = StkOverlayCategory {
                    id,
                    name: name.clone(),
                    icon: nf.new_category_icon.clone(),
                };
                out.categories.push(cat.clone());
                result.new_categories.push(cat);
                id
            }
        };
        let id = next_id;
        next_id += 1;
        // `vi`: dịch từ tên Anh khi `vi` chưa dịch (bằng tên gốc
        // hoặc rỗng) — khung nào đã có `vi` riêng thì giữ nguyên.
        let vi_src = if nf.vi.trim().is_empty() || nf.vi == nf.name {
            nf.name.as_str()
        } else {
            nf.vi.as_str()
        };
        let frame = StkOverlayFrame {
            id,
            name: nf.name.clone(),
            vi: stk_translate_frame_name(vi_src),
            file: getdis::stk_overlay_file_name(id, &nf.hash),
            icon: nf.icon.clone(),
            url: nf.url.clone(),
            category_id,
        };
        known_hashes.insert(nf.hash);
        known_names.insert(getdis::normalize_frame_key(&nf.name));
        out.frames.push(frame.clone());
        result.added.push(frame);
    }
    (out, result)
}

/// Thêm khung mới vào overlay: gộp (lọc trùng) → ghi đĩa → đổi bộ
/// nhớ. Ghi đĩa lỗi thì giữ nguyên trạng thái cũ và báo lỗi.
pub fn stk_overlay_add_new(
    frames: Vec<NewStkFrame>,
) -> Result<StkOverlayAddResult, String> {
    let lock = stk_overlay_state();
    let mut state = lock.write().map_err(|_| "Khóa overlay khung bị lỗi.".to_string())?;
    let (merged, result) = merge_stk_overlay_frames(&state.raw, frames);
    if result.added.is_empty() {
        return Ok(result);
    }
    save_stk_overlay_state(&merged)?;
    let (leaked, urls) = build_stk_overlay_leaked(&merged.frames);
    state.raw = merged;
    state.leaked = leaked;
    state.urls = urls;
    Ok(result)
}

/// 1 mục khung ĐÃ GỘP (tĩnh + overlay): tên/icon + danh sách id khung
/// trong mục (tăng dần). Mục cũ có thêm khung overlay thì `last_frame`
/// dãn theo id lớn nhất; mục mới chỉ gồm khung overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StkCategoryView {
    pub id: u32,
    pub name: String,
    pub icon: String,
    pub first_frame: u32,
    pub last_frame: u32,
    pub frame_ids: Vec<u32>,
}

/// Toàn bộ mục đã gộp (11 mục tĩnh + mục mới từ overlay), theo id.
pub fn stk_categories_merged() -> Vec<StkCategoryView> {
    let overlay = stk_overlay_snapshot();
    let mut views: Vec<StkCategoryView> = STK_CATEGORIES
        .iter()
        .map(|c| StkCategoryView {
            id: c.id,
            name: c.name.to_string(),
            icon: c.icon.to_string(),
            first_frame: c.first_frame,
            last_frame: c.last_frame,
            frame_ids: (c.first_frame..=c.last_frame).collect(),
        })
        .collect();
    for f in &overlay.frames {
        if let Some(v) = views.iter_mut().find(|v| v.id == f.category_id) {
            if !v.frame_ids.contains(&f.id) {
                v.frame_ids.push(f.id);
            }
        } else if let Some(cat) = overlay
            .categories
            .iter()
            .find(|c| c.id == f.category_id)
        {
            if let Some(v) = views.iter_mut().find(|v| v.id == cat.id) {
                if !v.frame_ids.contains(&f.id) {
                    v.frame_ids.push(f.id);
                }
            } else {
                views.push(StkCategoryView {
                    id: cat.id,
                    name: cat.name.clone(),
                    icon: cat.icon.clone(),
                    first_frame: f.id,
                    last_frame: f.id,
                    frame_ids: vec![f.id],
                });
            }
        }
        // Khung trỏ mục không tồn tại (overlay hỏng) → bỏ qua, không crash.
    }
    for v in views.iter_mut() {
        v.frame_ids.sort_unstable();
        if let (Some(&first), Some(&last)) = (v.frame_ids.first(), v.frame_ids.last()) {
            v.first_frame = first;
            v.last_frame = last;
        }
    }
    views.sort_by_key(|v| v.id);
    views
}

/// Tra mục đã gộp theo số (1–11 tĩnh, 12+ mục mới). Ngoài khoảng → None.
pub fn stk_category_view(id: u32) -> Option<StkCategoryView> {
    stk_categories_merged().into_iter().find(|c| c.id == id)
}

/// Toàn bộ khung trong 1 mục ĐÃ GỘP (tĩnh + overlay, theo id tăng dần).
pub fn stk_frames_in_category(category_id: u32) -> Vec<&'static StkDecoration> {
    let Some(view) = stk_category_view(category_id) else {
        return Vec::new();
    };
    view.frame_ids
        .iter()
        .filter_map(|id| stk_decoration(*id))
        .collect()
}

/// Toàn bộ khung TĨNH trong 1 mục (chỉ catalog gốc, không overlay) —
/// dùng để suy bảng từ khóa gán mục cho /get dis.
pub fn stk_frames_in_category_static(category_id: u32) -> Vec<&'static StkDecoration> {
    let Some(c) = stk_category(category_id) else {
        return Vec::new();
    };
    // Mục 11 (Premium) lấy từ catalog Premium tĩnh, các mục 1–10 lấy
    // từ catalog gốc.
    (c.first_frame..=c.last_frame)
        .filter_map(|id| {
            if id <= STK_TOTAL_FRAMES as u32 {
                STK_CATALOG.get((id - 1) as usize)
            } else {
                STK_PREMIUM_CATALOG.get((id - STK_PREMIUM_FIRST_ID) as usize)
            }
        })
        .collect()
}

/// Text kèm thẻ Canvas bảng mục — đúng mẫu user chốt 2026-11-27
/// ~09:18, chỉ đổi các con số theo SỐ THẬT (tổng khung động +
/// số mục động từ catalog đã gộp, không hardcode 200/10).
/// Dòng cuối mẫu bị cắt cụt ("stk dis 1") được hoàn thiện theo dạng
/// đầy đủ ở chân bảng ảnh mẫu 1 ("(Ví dụ: stk dis 1)").
/// `tag` là "@tên" của người gọi (router điền + gắn mention).
pub fn stk_category_table_text(tag: &str) -> String {
    let total = stk_total_frames();
    let ncats = stk_categories_merged().len();
    format!(
        "{tag} ✨ BẢNG MỤC KHUNG AVATAR DISCORD ({total} KHUNG) ✨\n\
         ━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
         ⚠️ Đã xoá khung trùng màu, đánh lại số khung — số /stk dis <n> đã đổi, xem lại bảng mục.\n\
         📖 Xem chi tiết danh sách khung: stk dis muc <1-{ncats}>\n\
         👉 Ví dụ: stk dis muc 1 (xem Mục 1 Anime & Biểu Cảm)\n\
         🖼️ Ghép khung vào Avatar: stk dis <số_khung> (Ví dụ: stk dis 1)\n\
         \n\
         ✨ Lệnh mới:\n\
         🎲 /stk random — ghép khung ngẫu nhiên\n\
         🎨 /stk random mau — đổi màu khung ngẫu nhiên (bật/tắt: /stk random mau on|off)\n\
         👥 /stk đôi @người — ghép 2 avatar vào 1 khung\n\
         🏆 /stk top — khung dùng nhiều nhất tuần\n\
         🔍 /stk to <số> — khung to hơn 25%\n\
         🔎 /stk nhỏ <số> — khung nhỏ hơn 20%\n\
         🔄 /stk xoay <số> <độ> — xoay khung quanh tâm (-180..180)\n\
         \n\
         🆕 Tag / GIF / nhấp nháy:\n\
         /stk dis <số> @người — ghép khung lên avatar người được tag\n\
         /stk gif <số> — xuất file GIF động thay vì sticker WebP\n\
         ✨ Khung nhấp nháy (xuất GIF): stk nhay <số_khung> (Ví dụ: stk nhay 1)"
    )
}

/// Kết quả tách tham số /stk (port `parseArguments` + luồng `stk dis`
/// của code Python gốc: `stk dis <số>` ghép khung, `stk dis muc <m>`
/// xem chi tiết mục).
#[derive(Debug, Clone, Default)]
pub struct StkArgs {
    /// Không tham số / menu / help / list / `dis` trần → hiện bảng mục.
    pub menu: bool,
    /// Số khung (1–tổng động) nếu hợp lệ.
    pub decoration_id: Option<u32>,
    /// true khi lệnh là `/stk nhay <số>` (khung nhấp nháy, xuất GIF)
    /// thay vì `/stk dis <số>` (ghép khung tĩnh thành sticker).
    pub nhay: bool,
    /// Số mục (1–số mục động) khi xem chi tiết mục (`stk dis muc <m> [trang]`).
    pub category_id: Option<u32>,
    /// Trang chi tiết mục (mặc định 1; mỗi trang 20 khung).
    pub category_page: u32,
    /// `/stk random` (không màu) → random cả catalog.
    pub random: bool,
    /// `/stk random mau` (không on/off) → xem trạng thái chế độ
    /// random màu của nhóm (thẻ Canvas, không chạy random).
    pub random_mau_status: bool,
    /// `/stk random mau on|off` → bật/tắt random màu của nhóm
    /// (Some(true) = on, Some(false) = off).
    pub random_mau_toggle: Option<bool>,
    /// `/stk top` → xem khung dùng nhiều nhất tuần này.
    pub top: bool,
    /// `/stk đôi` → ghép avatar người gọi + người được tag.
    pub duo: bool,
    /// Số khung của `/stk đôi` (None = khung ngẫu nhiên).
    pub duo_frame_id: Option<u32>,
    /// `/stk gif <n>`: xuất file GIF động thay vì sticker WebP.
    pub gif: bool,
    /// `/stk to <n>` / `/stk nhỏ <n>`: hệ số cỡ khung (to = 1.25,
    /// nhỏ = 0.8); None = cỡ mặc định.
    pub scale: Option<f32>,
    /// `/stk xoay <n> <độ>`: góc xoay khung quanh tâm, độ,
    /// [-180, 180]; None = không xoay.
    pub rotate_degrees: Option<f32>,
    /// `/stk dis <n> @người`: ghép khung lên avatar người được tag
    /// (token thứ 3 bắt đầu bằng `@`); router resolve uid từ mentions
    /// thật của tin nhắn, không parse tên từ text.
    pub tagged: bool,
    /// Lỗi cú pháp (gửi kèm "⚠️ " như JS).
    pub error: Option<String>,
}

impl StkArgs {
    fn err(msg: impl Into<String>) -> Self {
        StkArgs {
            error: Some(msg.into()),
            ..Default::default()
        }
    }
}

/// Tách tham số /stk (giới hạn số khung/mục ĐỘNG theo catalog đã gộp —
/// /get dis thêm khung thì giới hạn tự tăng, không hardcode 188/11):
/// - không tham số / menu / help / list / `dis` → bảng mục.
/// - `premium [trang]` → chi tiết mục Premium (mục 11).
/// - `dis muc <1-N> [trang]` → chi tiết mục.
/// - `dis <1-T>` hoặc `<1-T>` → ghép khung số đó.
/// - `nhay <1-T>` → khung tĩnh thành nhấp nháy, xuất GIF.
/// - `to|nhỏ <1-T> [@người]` → khung to hơn 25% / nhỏ hơn 20%.
/// - `xoay <1-T> <độ -180..180> [@người]` → xoay khung quanh tâm.
/// - còn lại → lỗi cú pháp.
pub fn parse_stk_args(args: &[String]) -> StkArgs {
    let total = stk_total_frames() as u32;
    let ncats = stk_categories_merged().len() as u32;
    let tokens: Vec<String> = args
        .iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect();

    if tokens.is_empty()
        || ["menu", "help", "list"].contains(&tokens[0].to_lowercase().as_str())
    {
        return StkArgs {
            menu: true,
            category_page: 1,
            ..Default::default()
        };
    }

    // `/stk random` — random 1 khung trong catalog. Random màu là
    // RECOLOR (chế độ theo nhóm, không phải nhập màu): chỉ có 2 dạng
    // kèm theo là `random mau` (xem trạng thái) và `random mau on|off`
    // (công tắc nhóm, chỉ admin bot). Mọi token khác sau `random` đều
    // là sai cú pháp (user không nhập màu).
    if tokens[0].to_lowercase() == "random" {
        if tokens.len() == 1 {
            return StkArgs {
                random: true,
                ..Default::default()
            };
        }
        let is_mau = {
            let t = tokens[1].to_lowercase();
            t == "mau" || t == "màu"
        };
        // `/stk random mau on|off` — công tắc random màu của nhóm.
        // Phải xét TRƯỚC nhánh "mau" trần.
        if tokens.len() == 3
            && is_mau
            && ["on", "off"].contains(&tokens[2].to_lowercase().as_str())
        {
            return StkArgs {
                random: true,
                random_mau_toggle: Some(tokens[2].eq_ignore_ascii_case("on")),
                ..Default::default()
            };
        }
        // `/stk random mau` — thẻ trạng thái BẬT/TẮT, không chạy random.
        if tokens.len() == 2 && is_mau {
            return StkArgs {
                random: true,
                random_mau_status: true,
                ..Default::default()
            };
        }
        return StkArgs::err(
            "Cú pháp: /stk random, /stk random mau, /stk random mau on|off.".to_string(),
        );
    }

    // `/stk top` — khung dùng nhiều nhất tuần này (thẻ Canvas).
    if tokens[0].to_lowercase() == "top" {
        if tokens.len() != 1 {
            return StkArgs::err(
                "Cú pháp: /stk top để xem khung dùng nhiều nhất tuần này.".to_string(),
            );
        }
        return StkArgs {
            top: true,
            ..Default::default()
        };
    }

    // `/stk đôi [@tên] [số khung]` — ghép avatar người gọi + người
    // được tag vào chung 1 khung. Tag lấy từ mentions của tin nhắn,
    // KHÔNG parse từ text (tên có thể chứa số/khoảng trắng); token
    // "@Tên" trong args bỏ qua. Chỉ nhận tối đa 1 số khung.
    if tokens[0].to_lowercase() == "doi" || tokens[0].to_lowercase() == "đôi" {
        let mut frame_id = None;
        for t in &tokens[1..] {
            if is_stk_number(t) {
                let n = t.parse::<u32>().unwrap_or(0);
                if !(1..=total).contains(&n) {
                    return StkArgs::err(format!(
                        "Khung #{n} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                    ));
                }
                if frame_id.is_some() {
                    return StkArgs::err(
                        "Cú pháp: /stk đôi [số khung] @tên (chỉ 1 số khung).".to_string(),
                    );
                }
                frame_id = Some(n);
            }
        }
        return StkArgs {
            duo: true,
            duo_frame_id: frame_id,
            ..Default::default()
        };
    }

    if tokens[0].to_lowercase() == "premium" {
        // `/stk premium [trang]` → chi tiết mục Premium (mục 11).
        let mut page = 1u32;
        if tokens.len() == 2 {
            match tokens[1].parse::<u32>() {
                Ok(p) if p >= 1 => page = p,
                _ => {
                    return StkArgs::err(
                        "Cú pháp: /stk premium [trang] (ví dụ: /stk premium).".to_string(),
                    );
                }
            }
        } else if tokens.len() > 2 {
            return StkArgs::err(
                "Cú pháp: /stk premium [trang] (ví dụ: /stk premium).".to_string(),
            );
        }
        return StkArgs {
            category_id: Some(11),
            category_page: page,
            ..Default::default()
        };
    }

    if tokens[0].to_lowercase() == "nhay" {
        // `/stk nhay <số>` → khung tĩnh thành nhấp nháy, xuất GIF.
        // Lỗi số ngoài khoảng báo Y HỆT `dis` ("không tồn tại").
        if tokens.len() != 2 || !is_stk_number(&tokens[1]) {
            return StkArgs::err(format!(
                "Cú pháp: /stk nhay <1-{total}> để làm khung nhấp nháy (ví dụ: /stk nhay 12)."
            ));
        }
        let decoration_id = tokens[1].parse::<u32>().unwrap_or(0);
        if !(1..=total).contains(&decoration_id) {
            return StkArgs {
                nhay: true,
                decoration_id: Some(decoration_id),
                error: Some(format!(
                    "Khung #{decoration_id} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                )),
                ..Default::default()
            };
        }
        return StkArgs {
            nhay: true,
            decoration_id: Some(decoration_id),
            ..Default::default()
        };
    }

    if tokens[0].to_lowercase() == "dis" {
        if tokens.len() == 1 {
            return StkArgs {
                menu: true,
                category_page: 1,
                ..Default::default()
            };
        }
        // `stk dis muc <m> [trang]`.
        if tokens[1].to_lowercase() == "muc" {
            if tokens.len() < 3 || tokens.len() > 4 {
                return StkArgs::err(format!(
                    "Cú pháp: /stk dis muc <1-{ncats}> (ví dụ: /stk dis muc 1)."
                ));
            }
            let Some(m) = tokens[2].parse::<u32>().ok() else {
                return StkArgs::err(format!(
                    "Cú pháp: /stk dis muc <1-{ncats}> (ví dụ: /stk dis muc 1)."
                ));
            };
            if stk_category_view(m).is_none() {
                return StkArgs::err(format!(
                    "Mục #{m} không tồn tại. Vui lòng chọn từ 1 đến {ncats}."
                ));
            }
            let mut page = 1u32;
            if tokens.len() == 4 {
                match tokens[3].parse::<u32>() {
                    Ok(p) if p >= 1 => page = p,
                    _ => {
                        return StkArgs::err(format!(
                            "Cú pháp: /stk dis muc <1-{ncats}> [trang] (ví dụ: /stk dis muc 1 2)."
                        ));
                    }
                }
            }
            return StkArgs {
                category_id: Some(m),
                category_page: page,
                ..Default::default()
            };
        }
        // `stk dis <số> [@người]`: ghép khung lên avatar mình, hoặc
        // avatar người được tag khi có token `@...` ở vị trí thứ 3
        // (tên hiển thị có khoảng trắng thì tách thành nhiều token —
        // chỉ cần token đầu bắt đầu bằng `@`, router resolve uid từ
        // mentions thật của tin nhắn, không parse tên).
        if tokens.len() < 2
            || !is_stk_number(&tokens[1])
            || (tokens.len() > 2 && !tokens[2].starts_with('@'))
            || (tokens.len() > 2 && tokens[2].len() < 2)
        {
            return StkArgs::err(format!(
                "Cú pháp: /stk dis <1-{total}> [@người] để ghép khung, /stk dis muc <1-{ncats}> để xem chi tiết mục."
            ));
        }
        let decoration_id = tokens[1].parse::<u32>().unwrap_or(0);
        if !(1..=total).contains(&decoration_id) {
            return StkArgs {
                decoration_id: Some(decoration_id),
                tagged: tokens.len() > 2,
                error: Some(format!(
                    "Khung #{decoration_id} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                )),
                ..Default::default()
            };
        }
        return StkArgs {
            decoration_id: Some(decoration_id),
            tagged: tokens.len() > 2,
            ..Default::default()
        };
    }

    if tokens[0].to_lowercase() == "gif" {
        // `stk gif <số>` → xuất file GIF động (song song với `dis`).
        if tokens.len() != 2 || !is_stk_number(&tokens[1]) {
            return StkArgs::err(format!(
                "Cú pháp: /stk gif <1-{total}> để xuất file GIF động."
            ));
        }
        let decoration_id = tokens[1].parse::<u32>().unwrap_or(0);
        if !(1..=total).contains(&decoration_id) {
            return StkArgs {
                decoration_id: Some(decoration_id),
                gif: true,
                error: Some(format!(
                    "Khung #{decoration_id} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                )),
                ..Default::default()
            };
        }
        return StkArgs {
            decoration_id: Some(decoration_id),
            gif: true,
            ..Default::default()
        };
    }

    // `/stk to <số> [@người]` / `/stk nhỏ <số> [@người]` — chỉnh
    // cỡ khung so với mặc định (to = 1.25x, nhỏ = 0.8x). Số khung
    // ngoài khoảng báo lỗi "không tồn tại" Y HỆT `dis`; token `@`
    // thì router resolve uid từ mentions thật như `dis`.
    let first = tokens[0].to_lowercase();
    if first == "to" || first == "nhỏ" || first == "nho" {
        let (scale, label) = if first == "to" {
            (1.25f32, "to")
        } else {
            (0.8f32, "nhỏ")
        };
        if tokens.len() < 2
            || tokens.len() > 3
            || !is_stk_number(&tokens[1])
            || (tokens.len() == 3 && (!tokens[2].starts_with('@') || tokens[2].len() < 2))
        {
            return StkArgs::err(format!(
                "Cú pháp: /stk {label} <1-{total}> [@người] để đổi cỡ khung (ví dụ: /stk {label} 12)."
            ));
        }
        let decoration_id = tokens[1].parse::<u32>().unwrap_or(0);
        if !(1..=total).contains(&decoration_id) {
            return StkArgs {
                decoration_id: Some(decoration_id),
                scale: Some(scale),
                tagged: tokens.len() == 3,
                error: Some(format!(
                    "Khung #{decoration_id} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                )),
                ..Default::default()
            };
        }
        return StkArgs {
            decoration_id: Some(decoration_id),
            scale: Some(scale),
            tagged: tokens.len() == 3,
            ..Default::default()
        };
    }

    // `/stk xoay <số> <độ> [@người]` — xoay khung quanh tâm, giữ
    // alpha, nền trong suốt. Độ trong [-180, 180]; ngoài khoảng →
    // lỗi cú pháp. Số khung ngoài khoảng báo Y HỆT `dis`.
    if first == "xoay" {
        if tokens.len() < 3
            || tokens.len() > 4
            || !is_stk_number(&tokens[1])
            || (tokens.len() == 4 && (!tokens[3].starts_with('@') || tokens[3].len() < 2))
        {
            return StkArgs::err(format!(
                "Cú pháp: /stk xoay <1-{total}> <độ -180..180> [@người] (ví dụ: /stk xoay 12 15)."
            ));
        }
        let decoration_id = tokens[1].parse::<u32>().unwrap_or(0);
        let degrees: f32 = match tokens[2].parse() {
            Ok(d) if (-180.0..=180.0).contains(&d) => d,
            _ => {
                return StkArgs::err(format!(
                    "Cú pháp: /stk xoay <1-{total}> <độ -180..180> [@người] (ví dụ: /stk xoay 12 15)."
                ));
            }
        };
        if !(1..=total).contains(&decoration_id) {
            return StkArgs {
                decoration_id: Some(decoration_id),
                rotate_degrees: Some(degrees),
                tagged: tokens.len() == 4,
                error: Some(format!(
                    "Khung #{decoration_id} không tồn tại. Vui lòng chọn từ 1 đến {total}."
                )),
                ..Default::default()
            };
        }
        return StkArgs {
            decoration_id: Some(decoration_id),
            rotate_degrees: Some(degrees),
            tagged: tokens.len() == 4,
            ..Default::default()
        };
    }

    if tokens.len() != 1 || !is_stk_number(&tokens[0]) {
        return StkArgs::err(format!(
            "Cú pháp: /stk để xem bảng mục, /stk dis muc <1-{ncats}> để xem chi tiết mục, /stk dis <1-{total}> [@người] để ghép khung, /stk gif <1-{total}> để xuất file GIF động."
        ));
    }

    // Số trần `/stk 1` là SAI CÚ PHÁP (user chốt 2026-11-28): cú pháp
    // đúng là `/stk dis <số>`, cho đúng với `/stk dis muc <số>`.
    StkArgs::err(format!(
        "Cú pháp: /stk dis <1-{total}> [@người] để ghép khung, /stk dis muc <1-{ncats}> để xem chi tiết mục, /stk gif <1-{total}> để xuất file GIF động."
    ))
}

/// Số 1–3 chữ số (regex JS /^\d{1,3}$/).
fn is_stk_number(s: &str) -> bool {
    !s.is_empty() && s.len() <= 3 && s.chars().all(|c| c.is_ascii_digit())
}

/// Danh sách id khung thật từ overlay đã cho (tĩnh 1–168 + Premium 201–220 + id
/// overlay), tăng dần, không trùng. Hàm thuần để test được với
/// overlay có lỗ hổng mà không cần chạm global.
fn stk_all_frame_ids_from(overlay_frames: &[StkOverlayFrame]) -> Vec<u32> {
    let mut ids: Vec<u32> = (1..=168)
        .chain(STK_PREMIUM_FIRST_ID..=STK_PREMIUM_LAST_ID)
        .collect();
    ids.extend(overlay_frames.iter().map(|f| f.id));
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Toàn bộ id khung THẬT đang có (tĩnh 1–168 + Premium 201–220 +
/// overlay /get dis), tăng dần, không lỗ hổng. Overlay có thể bị
/// xóa bớt khung nên `1..=stk_total_frames()` KHÔNG phải danh sách
/// id thật — random theo khoảng đó có thể trúng id đã xóa (live
/// 2026-12-03: `/stk random` → "Không tìm thấy khung #312" trong
/// khi bảng mục ghi 317 khung). Mọi chỗ chọn ngẫu nhiên phải lấy
/// từ danh sách này, không random số trong khoảng rồi lookup.
pub fn stk_all_frame_ids() -> Vec<u32> {
    stk_all_frame_ids_from(&stk_overlay_snapshot().frames)
}

/// Chọn ngẫu nhiên 1 phần tử TRONG danh sách id đã cho — không
/// bao giờ trả id ngoài danh sách (kể cả khi danh sách có lỗ).
/// Danh sách rỗng (không thể) → 1.
fn stk_pick_random_id(ids: &[u32]) -> u32 {
    ids.choose(&mut rand::thread_rng()).copied().unwrap_or(1)
}

/// Chọn ngẫu nhiên 1 khung trong catalog (cả 260 khung khi đủ).
/// Catalog rỗng (không thể) → 1.
pub fn stk_random_frame_id() -> u32 {
    stk_pick_random_id(&stk_all_frame_ids())
}

/// Số khung hiển thị tối đa trong /stk top.
pub const STK_TOP_LIMIT: usize = 10;

/// Bucket tuần của /stk top: tuần bắt đầu 00:00 thứ 2 (UTC).
/// 1970-01-01 là thứ 5 nên cộng 3 ngày rồi chia 7 — bucket đổi đúng
/// 00:00 thứ 2, không cần chrono.
pub fn stk_week_bucket(now_unix_secs: u64) -> u64 {
    (now_unix_secs / 86_400 + 3) / 7
}

/// Cộng 1 lượt dùng cho khung `frame_id` vào đếm tuần; sang tuần mới
/// (bucket khác) thì reset đếm trước khi cộng.
pub fn stk_top_record(
    counts: &mut std::collections::HashMap<u32, u64>,
    week: &mut u64,
    now_unix_secs: u64,
    frame_id: u32,
) {
    let bucket = stk_week_bucket(now_unix_secs);
    if *week != bucket {
        *week = bucket;
        counts.clear();
    }
    *counts.entry(frame_id).or_insert(0) += 1;
}

/// Top khung theo lượt dùng, giảm dần; hòa thì id nhỏ trước. Cắt ở
/// `limit` (mặc định [`STK_TOP_LIMIT`]).
pub fn stk_top_sorted(
    counts: &std::collections::HashMap<u32, u64>,
    limit: usize,
) -> Vec<(u32, u64)> {
    let mut v: Vec<(u32, u64)> = counts.iter().map(|(&k, &c)| (k, c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(limit);
    v
}

/// Text hướng dẫn 1 dòng khi /stk đôi thiếu tag (router trả thẳng,
/// không crash).
pub fn stk_duo_usage_text() -> String {
    "⚠️ /stk đôi cần tag 1 người: /stk đôi @tên (kèm số khung: /stk đôi 12 @tên).".to_string()
}

/// Caption kèm thẻ top khung (bắt đầu bằng @tag như bảng mục; JOHNTRAN
/// dưới tag do listen.rs chèn khi gửi).
pub fn stk_top_caption_text(tag: &str, total: u64, shown: usize) -> String {
    if shown == 0 {
        format!(
            "{tag} 🏆 TOP KHUNG /stk — TUẦN NÀY 🏆\n\
             ━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
             📊 Chưa có lượt dùng nào trong tuần này.\n\
             👉 Gõ /stk dis <số> để ghép khung, /stk random thử vận may."
        )
    } else {
        format!(
            "{tag} 🏆 TOP KHUNG /stk — TUẦN NÀY 🏆\n\
             ━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
             📊 Tổng {total} lượt ghép trong tuần · Top {shown} khung\n\
             👉 Gõ /stk dis <số> để ghép khung, /stk random thử vận may."
        )
    }
}

/// Caption kèm thẻ trạng thái random màu (bắt đầu bằng @tag như bảng
/// mục; JOHNTRAN dưới tag do listen.rs chèn khi gửi).
pub fn stk_random_mau_status_caption_text(tag: &str, enabled: bool) -> String {
    if enabled {
        format!(
            "{tag} 🎨 RANDOM MÀU: BẬT 🎨\n\
             ━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
             ✅ Chế độ đổi màu khung ngẫu nhiên đang BẬT trong nhóm này.\n\
             👉 /stk dis <số> và /stk random sẽ đổi màu khung ngẫu nhiên.\n\
             🚫 Tắt: /stk random mau off (chỉ admin bot)."
        )
    } else {
        format!(
            "{tag} 🎨 RANDOM MÀU: TẮT 🎨\n\
             ━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\
             ⏸️ Chế độ đổi màu khung ngẫu nhiên đang TẮT trong nhóm này.\n\
             👉 Khung giữ màu gốc như hiện tại.\n\
             ✅ Bật: /stk random mau on (chỉ admin bot)."
        )
    }
}

/// Text hướng dẫn /stk (port `helpText`, cập nhật theo luồng mục mới;
/// số khung/mục ĐỘNG theo catalog đã gộp).
pub fn stk_help_text(prefix: &str) -> String {
    let total = stk_total_frames();
    let ncats = stk_categories_merged().len();
    format!(
        "✨ DISCORD AVATAR DECORATION — {total} KHUNG ✨\n\
         \n\
         Xem bảng mục: {prefix}stk\n\
         Xem chi tiết mục: {prefix}stk dis muc <1-{ncats}>\n\
         Xem khung Premium (miễn phí): {prefix}stk premium\n\
         \n\
         ✨ Lệnh mới:\n\
         🎲 {prefix}stk random — ghép khung ngẫu nhiên\n\
         🎨 {prefix}stk random mau — đổi màu khung ngẫu nhiên (bật/tắt: {prefix}stk random mau on|off)\n\
         👥 {prefix}stk đôi @người — ghép 2 avatar vào 1 khung\n\
         🏆 {prefix}stk top — khung dùng nhiều nhất tuần\n\
         🔍 {prefix}stk to <số> — khung to hơn 25%\n\
         🔎 {prefix}stk nhỏ <số> — khung nhỏ hơn 20%\n\
         🔄 {prefix}stk xoay <số> <độ> — xoay khung quanh tâm (-180..180)\n\
         \n\
         Khung nhấp nháy (xuất GIF): {prefix}stk nhay <1-{total}>\n\
         1. Reply vào ảnh, sticker, GIF hoặc video.\n\
         2. Gõ: {prefix}stk dis <1-{total}> [@người]\n\
         \n\
         🆕 Tag / GIF:\n\
         {prefix}stk dis <số> @người — ghép khung lên avatar người được tag\n\
         {prefix}stk gif <số> — xuất file GIF động thay vì sticker WebP\n\
         \n\
         Ví dụ: {prefix}stk dis 12\n\
         Ghép lên avatar người được tag: {prefix}stk dis 12 @An\n\
         Không reply media? Bot sẽ thử dùng avatar Zalo của người gửi lệnh (hoặc của người được tag)."
    )
}

/// Chạy lệnh /stk: trả về bước tiếp theo cho router.
/// - Không tham số / menu / help / list / `dis` trần → bảng mục
///   (thẻ Canvas Aurora + text mẫu kèm @mention).
/// - `dis muc <1-N> [trang]` → chi tiết mục (thẻ Canvas Aurora).
/// - `premium [trang]` → chi tiết mục Premium (mục 11).
/// - `random` → khung ngẫu nhiên (cả catalog).
/// - `random mau` → thẻ trạng thái chế độ random màu (RECOLOR).
/// - `random mau on|off` → bật/tắt random màu của nhóm.
/// - `top` → thẻ top khung tuần này.
/// - `đôi [@tên] [số]` → ghép avatar người gọi + người được tag.
/// - Lỗi cú pháp → text "⚠️ ..." y hệt JS.
/// - Khung hợp lệ → [`AutoStep::ProcessStk`] (router resolve media rồi
///   xử lý qua service Discord — xem mục 4 đầu file).
/// - `nhay <số>` hợp lệ → [`AutoStep::ProcessStkNhay`] (khung nhấp
///   nháy, xuất GIF — cùng đường resolve nguồn với `ProcessStk`).
/// - `to|nhỏ <số>` / `xoay <số> <độ>` hợp lệ →
///   [`AutoStep::ProcessStkTransform`] (đổi cỡ/xoay khung, còn lại
///   y hệt `ProcessStk`).
pub fn stk_plan(args: &[String], prefix: &str) -> AutoStep {
    let options = parse_stk_args(args);
    if options.menu {
        return AutoStep::SendStkCategoryTable;
    }
    if let Some(err) = options.error {
        return AutoStep::Reply(format!("⚠️ {err}"));
    }
    if options.random {
        if let Some(enabled) = options.random_mau_toggle {
            return AutoStep::SetStkRandomMauEnabled { enabled };
        }
        if options.random_mau_status {
            return AutoStep::SendStkRandomMauStatus;
        }
        return AutoStep::ProcessStkRandom;
    }
    if options.top {
        return AutoStep::SendStkTop;
    }
    if options.duo {
        return AutoStep::ProcessStkDuo {
            decoration_id: options.duo_frame_id,
        };
    }
    if let Some(category_id) = options.category_id {
        return AutoStep::SendStkCategoryDetail {
            category_id,
            page: options.category_page.max(1),
        };
    }
    if let Some(id) = options.decoration_id {
        if stk_decoration(id).is_none() {
            return AutoStep::Reply(format!("❌ Không tìm thấy khung #{id}."));
        }
        if options.nhay {
            return AutoStep::ProcessStkNhay { decoration_id: id };
        }
        if options.gif {
            return AutoStep::ProcessStkGif { decoration_id: id };
        }
        if options.scale.is_some() || options.rotate_degrees.is_some() {
            return AutoStep::ProcessStkTransform {
                decoration_id: id,
                scale: options.scale.unwrap_or(1.0),
                rotate_degrees: options.rotate_degrees.unwrap_or(0.0),
            };
        }
        return AutoStep::ProcessStk { decoration_id: id };
    }
    AutoStep::Reply(stk_help_text(prefix))
}

/// Ghi chú thêm vào text SUCCESS của `/stk to|nhỏ|xoay`: cỡ/góc
/// khung đã dùng ("🔍 Khung to hơn 25%", "🔍 Khung nhỏ hơn 20%",
/// "🔄 Khung xoay 15°"). `scale` = 1.0 và `rotate` = 0 → chuỗi rỗng.
pub fn stk_transform_success_note(scale: f32, rotate_degrees: f32) -> String {
    let mut parts: Vec<String> = Vec::new();
    if (scale - 1.0).abs() >= f32::EPSILON {
        if scale > 1.0 {
            parts.push(format!("🔍 Khung to hơn {}%", ((scale - 1.0) * 100.0).round() as i32));
        } else {
            parts.push(format!("🔍 Khung nhỏ hơn {}%", ((1.0 - scale) * 100.0).round() as i32));
        }
    }
    if rotate_degrees.abs() >= f32::EPSILON {
        let deg = if rotate_degrees.fract() == 0.0 {
            format!("{}", rotate_degrees as i32)
        } else {
            format!("{rotate_degrees:.1}")
        };
        parts.push(format!("🔄 Khung xoay {deg}°"));
    }
    parts.join(" · ")
}

/// Text SUCCESS sau khi gửi GIF `/stk nhay` — cùng mẫu `/stk dis`
/// ("@tag\nJOHNTRAN\nSUCCESS\n..."), thêm chữ "nhấp nháy" + số
/// khung đã dùng để user biết khung nào vừa làm GIF.
pub fn stk_nhay_success_text(tag: &str, decor_display: &str, decoration_id: u32) -> String {
    format!("{tag}\nJOHNTRAN\nSUCCESS\nĐã thêm khung Discord nhấp nháy #{decoration_id} [{decor_display}]")
}

/// Text lỗi khi tạo sticker Discord thất bại (port nhánh catch của job
/// trong core/stk/command.js). `error_id` là mã 8 ký tự router tự sinh,
/// `stage` là giai đoạn lỗi, `details` là mô tả (cắt 280 ký tự).
pub fn stk_process_error_text(
    tag: &str,
    error_id: &str,
    stage: &str,
    details: &str,
) -> String {
    let details_short: String = details.chars().take(280).collect();
    format!(
        "{tag}\n❌ Đã xảy ra lỗi khi tạo sticker Discord.\nMã lỗi: {error_id}\nGiai đoạn: {stage}\n{details_short}"
    )
}

// ===========================================================================
// autodown — plugins/commands/autodown.js (chỉ phần lệnh `run`)
// ===========================================================================

pub const AUTODOWN_NAME: &str = "autodown";
pub const AUTODOWN_ALIASES: &[&str] = &["autodl"];
/// Role hiển thị của lệnh (menu): 2 = on/off chỉ admin bot; xem status
/// vẫn mở cho mọi người — enforcement thật nằm ở arm "autodown" trong
/// router, không phải const này.
pub const AUTODOWN_ROLE: u8 = 2;
pub const AUTODOWN_COOLDOWN_SECS: u64 = 3;

/// Cấu hình autodown (port `DEFAULTS` + `global.config.autodown`).
/// Router truyền config đã gộp (mặc định dưới đây khi không có config).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutodownConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_rate_max")]
    pub rate_limit_max: u32,
    #[serde(default = "default_rate_window_ms")]
    pub rate_limit_window_ms: u64,
    #[serde(default = "default_circuit_fail")]
    pub circuit_fail_threshold: u32,
    #[serde(default = "default_circuit_cooldown_ms")]
    pub circuit_cooldown_ms: u64,
    #[serde(default = "default_dedup_ttl_ms")]
    pub url_dedup_ttl_ms: u64,
    #[serde(default = "default_cache_ttl_ms")]
    pub cache_ttl_ms: u64,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent_downloads: u32,
    #[serde(default = "default_max_video_mb")]
    pub max_video_mb: u32,
    /// Đường dẫn binary yt-dlp — trình tải chính của autodown
    /// (1000+ trang: YouTube, TikTok, Facebook, Instagram, Twitter/X...).
    /// `"yt-dlp"` = tìm qua PATH; có thể ghi đường dẫn tuyệt đối,
    /// vd `/opt/homebrew/bin/yt-dlp`. Máy chạy bot cần cài yt-dlp
    /// (`brew install yt-dlp` trên Mac) — thiếu binary thì autodown
    /// báo rõ về nhóm thay vì lỗi chung chung.
    #[serde(default = "default_yt_dlp_path")]
    pub yt_dlp_path: String,
}

fn default_true() -> bool {
    true
}
fn default_rate_max() -> u32 {
    5
}
fn default_rate_window_ms() -> u64 {
    300_000
}
fn default_circuit_fail() -> u32 {
    3
}
fn default_circuit_cooldown_ms() -> u64 {
    600_000
}
fn default_dedup_ttl_ms() -> u64 {
    120_000
}
fn default_cache_ttl_ms() -> u64 {
    600_000
}
fn default_max_concurrent() -> u32 {
    3
}
fn default_max_video_mb() -> u32 {
    200
}
fn default_yt_dlp_path() -> String {
    "yt-dlp".to_string()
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
            yt_dlp_path: "yt-dlp".to_string(),
        }
    }
}

/// Trạng thái runtime của pipeline autodown (router giữ; pipeline
/// `handleEvent` là phase sau nên ban đầu toàn 0/false).
#[derive(Debug, Clone, Default)]
pub struct AutodownStats {
    pub active_downloads: u32,
    /// Mạch nào đang mở: tiktok/youtube/meta/twitter/generic.
    pub circuits_open: HashMap<String, bool>,
}

/// Text trạng thái /autodown (port y hệt nhánh status trong autodown.js).
pub fn autodown_status_text(
    group_enabled: bool,
    cfg: &AutodownConfig,
    stats: &AutodownStats,
) -> String {
    let circuits = ["tiktok", "youtube", "meta", "twitter", "generic"]
        .iter()
        .map(|p| {
            let open = stats.circuits_open.get(*p).copied().unwrap_or(false);
            format!("{p}:{}", if open { "OPEN" } else { "ok" })
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "📥 AutoDown status\n\
         • Nhóm: {}\n\
         • Global enabled: {}\n\
         • Rate: {}/{}s\n\
         • Circuit: fail {}, cooldown {}s\n\
         • Cache TTL: {}s | Dedup: {}s\n\
         • Max concurrent: {} | Max video: {}MB\n\
         • Active downloads: {}\n\
         • Circuits: {circuits}\n\
         • yt-dlp: {}",
        if group_enabled { "BẬT" } else { "TẮT" },
        cfg.enabled,
        cfg.rate_limit_max,
        cfg.rate_limit_window_ms / 1000,
        cfg.circuit_fail_threshold,
        cfg.circuit_cooldown_ms / 1000,
        cfg.cache_ttl_ms / 1000,
        cfg.url_dedup_ttl_ms / 1000,
        cfg.max_concurrent_downloads,
        cfg.max_video_mb,
        stats.active_downloads,
        cfg.yt_dlp_path,
    )
}

/// Chạy lệnh /autodown: trả về bước tiếp theo cho router.
/// - `is_group`: chỉ dùng trong nhóm (JS check `type !== Group`).
/// - `group_enabled`: cờ autodown hiện tại của nhóm (router đọc từ
///   ThreadData — field chưa có, xem mục 3 đầu file; khi chưa có thì
///   coi như TẮT như JS `threadData?.autodown` falsy).
/// - `cfg`/`stats`: cấu hình + trạng thái runtime cho nhánh status.
pub fn autodown_plan(
    args: &[String],
    prefix: &str,
    is_group: bool,
    group_enabled: bool,
    cfg: &AutodownConfig,
    stats: &AutodownStats,
) -> AutoStep {
    if !is_group {
        return AutoStep::Reply("❌ /autodown chỉ dùng trong nhóm.".to_string());
    }

    let action = args
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "status".to_string());

    if action == "on" || action == "off" {
        let next = action == "on";
        return AutoStep::SetThreadFlagThenReply {
            key: "autodown",
            value: json!({ "enabled": next }),
            text: format!("✅ AutoDown đã {} cho nhóm này.", if next { "BẬT" } else { "TẮT" }),
        };
    }

    if action == "status" {
        return AutoStep::Reply(autodown_status_text(group_enabled, cfg, stats));
    }

    AutoStep::Reply(format!("Dùng: {prefix}autodown on|off|status"))
}

// ===========================================================================
// autosend — plugins/commands/autosend.js (chỉ phần lệnh `run`)
// ===========================================================================

pub const AUTOSEND_NAME: &str = "autosend";
pub const AUTOSEND_ALIASES: &[&str] = &[];
/// Role hiển thị của lệnh (menu): 2 = on/off chỉ admin bot; status/test
/// giữ support — enforcement thật nằm ở arm "autosend" trong router,
/// không phải const này.
pub const AUTOSEND_ROLE: u8 = 2;
pub const AUTOSEND_COOLDOWN_SECS: u64 = 2;

/// Câu theo giờ cố định (port y hệt `HOURLY_MESSAGES` trong autosend.js).
/// Giờ không có trong bảng (1–5h sáng) → bot im lặng.
pub const HOURLY_MESSAGES: &[(u32, &str)] = &[
    (0, "Khuya ròi, chúc ai còn thức một đêm an yên nhé🌙 Ngủ ngon cả nhà😴"),
    (6, "Chúc mọi người buổi sáng vui vẻ😉 Dậy sớm thành công rồi, cố lên nhé!💪"),
    (7, "Buổi sáng đầy năng lượng nhaa các bạn😙 Đi học đi làm thôi nào!"),
    (8, "Dậy đê ngủ như heo😒 Tính nướng tới bao giờ đây😠 Đi muộn giờ đó nha!"),
    (9, "Sáng năng suất rồi đó mọi người☕ Tập trung làm việc nào!"),
    (10, "Giờ làm việc chắc chắn rồi💼 Nhớ uống nước và nghỉ mắt nhé!"),
    (11, "Sắp đến giờ nghỉ trưa rồi🍱 Cố gắng lên nha!"),
    (12, "Chúc mọi người buổi trưa vui vẻ😋 Đừng bỏ bữa nhé!"),
    (13, "Nghỉ trưa xíu rồi bắt đầu buổi chiều nha😇"),
    (14, "Chúc mọi người buổi chiều vui vẻ🙌"),
    (15, "Buổi chiều đầy năng lượng😼 Chiều làm gì thì làm nào!"),
    (16, "Chiều rồi, xả stress thôi 🎉"),
    (17, "Hết giờ làm rồi về nhà thôi mọi người 😎"),
    (18, "Về nhà nhớ tắm rửa ăn uống nha 🚿🍚"),
    (19, "Tối rồi, nghỉ ngơi đi mọi người 🥱"),
    (20, "Tối nay có ai rảnh đi chơi hông nè? 😜"),
    (21, "Nhớ ăn tối đầy đủ nhé, giữ sức khỏe 💪"),
    (22, "Tối rồi, tắt điện thoại và đi ngủ thôi 📴🛌"),
    (23, "Khuya rùi ngủ ngon nhé các bạn😇 Ngủ sớm cho da đẹp dáng xinh nha💤"),
];

/// Câu theo giờ (None = giờ im lặng 1–5h).
pub fn hourly_message(hour: u32) -> Option<&'static str> {
    HOURLY_MESSAGES
        .iter()
        .find(|(h, _)| *h == hour)
        .map(|(_, m)| *m)
}

/// Khóa giờ đã gửi — "YYYY-MM-DD-HH" (port `hourKey`, giờ VN).
pub fn autosend_hour_key_at(unix_secs: u64) -> String {
    let (y, m, d, h, _) = vn_parts_at(unix_secs);
    format!("{y:04}-{m:02}-{d:02}-{h:02}")
}

/// Tin nhắn tự động của giờ hiện tại (port `autoMessage`).
/// None = giờ im lặng, không gửi.
pub fn autosend_tick_message_at(unix_secs: u64) -> Option<String> {
    let (_, _, _, h, min) = vn_parts_at(unix_secs);
    let body = hourly_message(h)?;
    Some(format!(
        "➢ 𝐍𝐨𝐭𝐢𝐟𝐢𝐜𝐚𝐭𝐢𝐨𝐧 🏆\n\
         ➝ Bây Giờ Là: {h:02}:{min:02}\n\
         ➝ Đây Là Tin Nhắn Tự Động)\n\
         ━━━━━━━━━━\n\
         [ 𝗡𝗢̣̂𝗜 𝗗𝗨𝗡𝗚 ]  {body}"
    ))
}

/// Quyết định tick gửi theo giờ cho 1 nhóm (port điều kiện trong
/// `onLoad` của autosend.js): nhóm phải bật (`auto_send=true`), chưa
/// gửi giờ này (`auto_send_hour` khác khóa giờ hiện tại), và giờ hiện
/// tại phải có câu theo giờ. Trả `Some(text)` khi tick này phải gửi,
/// `None` khi bỏ qua — tắt, đã gửi giờ này, hoặc giờ im lặng 1–5h sáng.
pub fn autosend_tick_due(state: &AutosendState, now_unix_secs: u64) -> Option<String> {
    if !state.enabled {
        return None;
    }
    let current = autosend_hour_key_at(now_unix_secs);
    if state.last_hour_key.as_deref() == Some(current.as_str()) {
        return None;
    }
    autosend_tick_message_at(now_unix_secs)
}

/// Tin nhắn gửi ngay khi bật autosend lần đầu (port nhánh bật trong run):
/// tin theo giờ hiện tại, hoặc fallback khi giờ im lặng.
pub fn autosend_welcome_message_at(unix_secs: u64) -> String {
    if let Some(msg) = autosend_tick_message_at(unix_secs) {
        return msg;
    }
    let mut rng = rand::thread_rng();
    let body = HOURLY_MESSAGES
        .choose(&mut rng)
        .map(|(_, m)| *m)
        .unwrap_or("");
    format!(
        "➢ 𝐍𝐨𝐭𝐢𝐟𝐢𝐜𝐚𝐭𝐢𝐨𝐧 🏆\n\
         ➝ Đây Là Tin Nhắn Tự Động (1 tiếng/lần)\n\
         ━━━━━━━━━━\n\
         [ 𝗡𝗢̣̂𝗜 𝗗𝗨𝗡𝗚 ]  {body}"
    )
}

/// Thời gian còn lại tới lần gửi kế tiếp, cho lệnh status
/// (port `nextSendText`).
pub fn autosend_next_send_text(last_hour_key: Option<&str>, now_unix_secs: u64) -> String {
    let current = autosend_hour_key_at(now_unix_secs);
    if last_hour_key == Some(current.as_str()) {
        let (_, _, _, h, _) = vn_parts_at(now_unix_secs);
        let next = (h + 1) % 24;
        format!("đã gửi giờ {h} — lần kế tiếp: {next:02}:00")
    } else {
        "sắp gửi (trong vài phút tới)".to_string()
    }
}

/// Trạng thái autosend của nhóm (router đọc từ ThreadData — field
/// `auto_send` / `auto_send_hour` chưa có, xem mục 3 đầu file).
#[derive(Debug, Clone, Default)]
pub struct AutosendState {
    pub enabled: bool,
    pub last_hour_key: Option<String>,
}

/// Chạy lệnh /autosend: trả về bước tiếp theo cho router.
/// - `is_group`: chỉ dùng trong nhóm (JS check `type === User`).
/// - `state`: trạng thái hiện tại của nhóm.
/// - `gif_urls`: URL GIF trang trí (assets/autosend.json, 64 gif imgur);
///   router chọn 1 URL ngẫu nhiên khi gửi tin chào mừng — tải lỗi thì
///   chỉ gửi text như JS.
/// - `now_unix_secs`: thời gian hiện tại (giờ VN, để test được).
pub fn autosend_plan(
    args: &[String],
    is_group: bool,
    state: &AutosendState,
    gif_urls: &[String],
    now_unix_secs: u64,
) -> AutoStep {
    if !is_group {
        return AutoStep::Reply("❌ Lệnh chỉ có thể dùng trong nhóm".to_string());
    }

    let action = args
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // ===== TEST: gửi ngay 1 tin thử (không đợi 1 tiếng) =====
    if action == "test" || action == "thu" {
        if !state.enabled {
            return AutoStep::Reply(
                "⚠️ Nhóm này chưa bật autosend. Gõ `autosend on` trước đã.".to_string(),
            );
        }
        // Gửi TIN THẬT theo giờ hiện tại + GIF (như tin chào mừng khi
        // bật): dùng lại step SetAutosendThenReply — router gửi
        // `immediate` qua send_autosend_welcome (text + GIF ngẫu nhiên).
        // Giữ nguyên trạng thái: không đổi cờ bật, không đánh dấu giờ
        // đã gửi (để tick theo giờ vẫn chạy bình thường).
        let gif_url = {
            let mut rng = rand::thread_rng();
            gif_urls.choose(&mut rng).cloned()
        };
        return AutoStep::SetAutosendThenReply {
            enabled: state.enabled,
            hour_key: state.last_hour_key.clone(),
            text: "📩 Đã gửi tin thử autosend.".to_string(),
            immediate: Some(AutosendSend {
                text: autosend_welcome_message_at(now_unix_secs),
                gif_url,
            }),
        };
    }

    if args.first().map(|s| s.as_str()) == Some("all") {
        return AutoStep::Reply(
            "❌ Không thể bật hàng loạt. Autosend chỉ bật/tắt trong từng nhóm: gõ `autosend on` / `autosend off` trong nhóm muốn điều khiển."
                .to_string(),
        );
    }

    // ===== STATUS =====
    if action == "status" || action == "stt" {
        let next = autosend_next_send_text(state.last_hour_key.as_deref(), now_unix_secs);
        return AutoStep::Reply(format!(
            "📩 Autosend nhóm này: {}\n⏱️ Nhịp gửi: 1 tiếng/lần — lần kế tiếp: {next}\nGõ autosend test để gửi tin thử ngay.",
            if state.enabled {
                "ĐANG BẬT ✅"
            } else {
                "ĐANG TẮT ❌"
            }
        ));
    }

    // ===== ON / OFF / toggle (không tham số → đảo trạng thái) =====
    let status = if action == "on" || action == "off" {
        action == "on"
    } else {
        !state.enabled
    };

    let text = format!(
        "📩 Autosend đã được {} cho nhóm này.",
        if status {
            "bật ✅ (1 tiếng/lần)"
        } else {
            "tắt ❌"
        }
    );

    // Bật xong gửi ngay 1 tin để người dùng THẤY nó chạy (lần đầu mỗi nhóm).
    // Ghi giờ hiện tại là "đã gửi" — tick tự động gửi lại từ giờ kế tiếp.
    if status && !state.enabled {
        let gif_url = {
            let mut rng = rand::thread_rng();
            gif_urls.choose(&mut rng).cloned()
        };
        return AutoStep::SetAutosendThenReply {
            enabled: true,
            hour_key: Some(autosend_hour_key_at(now_unix_secs)),
            text,
            immediate: Some(AutosendSend {
                text: autosend_welcome_message_at(now_unix_secs),
                gif_url,
            }),
        };
    }

    AutoStep::SetAutosendThenReply {
        enabled: status,
        hour_key: if status {
            Some(autosend_hour_key_at(now_unix_secs))
        } else {
            None
        },
        text,
        immediate: None,
    }
}

// ===========================================================================
// Kho GIF autosend — overlay runtime cho /add gif
// ===========================================================================
//
// Danh sách gốc (64 URL imgur) nằm trong `assets/autosend.json` và được
// router đọc từ đĩa lúc chạy (`Router::autosend_gif_urls`) — KHÔNG phải
// hằng compile-time. GIF thêm bằng `/add gif` KHÔNG sửa file gốc mà ghi
// vào overlay `data/autosend_gifs_extra.json` (dưới `data/*` → gitignored,
// không vào commit); lúc gửi, router gộp gốc + overlay (khử trùng, giữ
// thứ tự: gốc trước, thêm sau) rồi mới chọn ngẫu nhiên.

/// Đường dẫn overlay GIF autosend thêm bằng `/add gif` (tương đối theo
/// thư mục làm việc của bot, như `assets/autosend.json`).
pub const AUTOSEND_EXTRA_GIFS_FILE: &str = "data/autosend_gifs_extra.json";

/// Kích thước tối đa 1 GIF thêm bằng `/add gif` (giống cap ảnh theme).
pub const ADD_GIF_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Đọc danh sách GIF gốc (`assets/autosend.json`, 64 URL imgur).
/// File thiếu/hỏng → danh sách rỗng (autosend_plan tự bỏ qua GIF).
pub fn load_base_autosend_gifs() -> Vec<String> {
    load_base_autosend_gifs_from(Path::new("assets/autosend.json"))
}

pub fn load_base_autosend_gifs_from(path: &Path) -> Vec<String> {
    load_autosend_gif_list_from(path)
}

/// Đọc overlay GIF thêm bằng `/add gif`. File chưa có/hỏng → rỗng.
pub fn load_extra_autosend_gifs() -> Vec<String> {
    load_extra_autosend_gifs_from(Path::new(AUTOSEND_EXTRA_GIFS_FILE))
}

pub fn load_extra_autosend_gifs_from(path: &Path) -> Vec<String> {
    load_autosend_gif_list_from(path)
}

/// Đọc 1 file JSON danh sách URL (mảng string). Thiếu/hỏng/sai dạng → rỗng.
fn load_autosend_gif_list_from(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(list) = value.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Ghi overlay GIF (ghi atom: file tạm + rename, như save_local_decor_frame).
pub fn save_extra_autosend_gifs(urls: &[String]) -> Result<(), String> {
    save_extra_autosend_gifs_to(Path::new(AUTOSEND_EXTRA_GIFS_FILE), urls)
}

pub fn save_extra_autosend_gifs_to(path: &Path, urls: &[String]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let text = serde_json::to_string_pretty(urls).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Gộp danh sách gốc + overlay: gốc trước, thêm sau, khử trùng (giữ URL
/// xuất hiện đầu tiên). Dùng cho mọi chỗ chọn GIF autosend.
pub fn merge_autosend_gif_urls(base: &[String], extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(base.len() + extra.len());
    for url in base.iter().chain(extra.iter()) {
        if !out.iter().any(|u| u == url) {
            out.push(url.clone());
        }
    }
    out
}

/// Thêm 1 URL GIF vào overlay. Trả `(da_them, tong_sau_khi_gop)`:
/// - `da_them = false` khi URL đã có trong gốc hoặc overlay (không ghi lại).
/// - `tong_sau_khi_gop` = số GIF trong kho sau khi gộp (gốc + overlay).
pub fn add_extra_autosend_gif(url: &str) -> Result<(bool, usize), String> {
    add_extra_autosend_gif_at(
        url,
        Path::new("assets/autosend.json"),
        Path::new(AUTOSEND_EXTRA_GIFS_FILE),
    )
}

fn add_extra_autosend_gif_at(
    url: &str,
    base_path: &Path,
    extra_path: &Path,
) -> Result<(bool, usize), String> {
    let url = url.trim().to_string();
    let base = load_autosend_gif_list_from(base_path);
    let mut extra = load_extra_autosend_gifs_from(extra_path);
    if base.iter().any(|u| u == &url) || extra.iter().any(|u| u == &url) {
        let total = merge_autosend_gif_urls(&base, &extra).len();
        return Ok((false, total));
    }
    extra.push(url);
    save_extra_autosend_gifs_to(extra_path, &extra)?;
    let total = merge_autosend_gif_urls(&base, &extra).len();
    Ok((true, total))
}

// ===========================================================================
// Catalog 168 khung Discord (core/data/stkDiscord200.json)
// ===========================================================================
//
// Bảng này được sinh từ file catalog gốc của JS — xem STK_CATALOG ở cuối
// file. `stk_decoration(id)` tra theo số thứ tự 1–168.

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn s(v: &str) -> String {
        v.to_string()
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| s(x)).collect()
    }

    // ---------- helper JS-parse ----------
    #[test]
    fn js_parse_int_giong_js() {
        assert_eq!(js_parse_int("5"), Some(5));
        assert_eq!(js_parse_int("5abc"), Some(5));
        assert_eq!(js_parse_int("-12x"), Some(-12));
        assert_eq!(js_parse_int("abc"), None);
        assert_eq!(js_parse_int(""), None);
        assert_eq!(js_parse_int("0"), Some(0));
    }

    #[test]
    fn js_parse_float_giong_js() {
        assert_eq!(js_parse_float("1.5"), Some(1.5));
        assert_eq!(js_parse_float("2x"), Some(2.0));
        assert_eq!(js_parse_float("abc"), None);
    }

    #[test]
    fn fmt_delay_secs_giong_js() {
        assert_eq!(fmt_delay_secs(1500), "1.5");
        assert_eq!(fmt_delay_secs(1000), "1");
        assert_eq!(fmt_delay_secs(300), "0.3");
        assert_eq!(fmt_delay_secs(1200), "1.2");
        assert_eq!(fmt_delay_secs(30000), "30");
    }

    // ---------- giờ VN ----------
    #[test]
    fn vn_parts_utc_cong_7() {
        // 2026-11-25 00:00:00 UTC = 07:00 giờ VN.
        let (y, m, d, h, min) = vn_parts_at(1_795_564_800);
        assert_eq!((y, m, d, h, min), (2026, 11, 25, 7, 0));
        // 2026-11-25 17:00:00 UTC = 2026-11-26 00:00 giờ VN (qua ngày).
        let (y, m, d, h, min) = vn_parts_at(1_795_626_000);
        assert_eq!((y, m, d, h, min), (2026, 11, 26, 0, 0));
    }

    #[test]
    fn autosend_hour_key_format() {
        assert_eq!(autosend_hour_key_at(1_795_564_800), "2026-11-25-07");
    }

    // ---------- spam ----------
    fn write_spam_dir() -> (tempfile_path::TempDir, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "spam_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut f = std::fs::File::create(dir.join("vi.txt")).unwrap();
        writeln!(f, "# chú thích\n\nCâu một\nCâu hai").unwrap();
        let mut f = std::fs::File::create(dir.join("en.txt")).unwrap();
        writeln!(f, "Hello world").unwrap();
        (tempfile_path::TempDir(dir.clone()), dir)
    }

    // TempDir tự dọn khi drop (tránh phụ thuộc crate tempfile).
    mod tempfile_path {
        use std::path::PathBuf;
        pub struct TempDir(pub PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn load_spam_words_bo_chu_thich_va_dong_trong() {
        let (_guard, dir) = write_spam_dir();
        let words = load_spam_words(&dir);
        assert_eq!(words["vi"], vec!["Câu một", "Câu hai"]);
        assert_eq!(words["en"], vec!["Hello world"]);
    }

    #[test]
    fn parse_spam_args_day_du() {
        let langs = vec![s("vi"), s("en"), s("zh")];
        let a = parse_spam_args(
            &args(&["1234567890", "vi", "en", "Xin", "chào", "-t", "5", "-d", "1"]),
            &langs,
        );
        assert_eq!(a.targets, vec!["1234567890"]);
        assert_eq!(a.langs, vec!["vi", "en"]);
        assert_eq!(a.message, "Xin chào");
        assert_eq!(a.times, 5);
        assert_eq!(a.delay_ms, 1000);
    }

    #[test]
    fn parse_spam_args_t0_va_gioi_han() {
        let langs = vec![s("vi")];
        let a = parse_spam_args(&args(&["-t", "0"]), &langs);
        assert_eq!(a.times, 0); // 0 = không giới hạn
        let a = parse_spam_args(&args(&["-t", "9999"]), &langs);
        assert_eq!(a.times, 500); // kẹp tối đa 500
        let a = parse_spam_args(&args(&["-t", "abc"]), &langs);
        assert_eq!(a.times, 20); // sai → mặc định
        let a = parse_spam_args(&args(&["-d", "0.1"]), &langs);
        assert_eq!(a.delay_ms, 300); // kẹp tối thiểu 0.3s
        let a = parse_spam_args(&args(&["-d", "99"]), &langs);
        assert_eq!(a.delay_ms, 30_000); // kẹp tối đa 30s
    }

    #[test]
    fn build_spam_text_mention_dung_pos() {
        let (text, mentions) = build_spam_text(&[s("111"), s("222")], "hello");
        assert_eq!(text, "@.@. hello");
        assert_eq!(
            mentions,
            vec![
                Mention {
                    uid: s("111"),
                    name: String::new(),
                    pos: 0,
                    len: 2
                },
                Mention {
                    uid: s("222"),
                    name: String::new(),
                    pos: 2,
                    len: 2
                },
            ]
        );
    }

    #[test]
    fn spam_plan_usage_khi_khong_co_muc_tieu() {
        let (_guard, dir) = write_spam_dir();
        let step = spam_plan(&[], &[], "/", &dir, false);
        match step {
            AutoStep::Reply(t) => assert!(t.starts_with("⚠️ Cách dùng:")),
            _ => panic!("mong Reply usage, got {step:?}"),
        }
    }

    #[test]
    fn spam_plan_off_tra_ve_stop() {
        let (_guard, dir) = write_spam_dir();
        let step = spam_plan(&args(&["off"]), &[], "/", &dir, false);
        assert!(matches!(step, AutoStep::StopSpamJob));
    }

    #[test]
    fn spam_plan_start_tao_job_dung_tham_so() {
        let (_guard, dir) = write_spam_dir();
        let step = spam_plan(&args(&["1234567890", "-t", "5"]), &[], "/", &dir, false);
        match step {
            AutoStep::StartSpamJob {
                targets,
                times,
                delay_ms,
                start_text,
                ..
            } => {
                assert_eq!(targets, vec!["1234567890"]);
                assert_eq!(times, 5);
                assert_eq!(delay_ms, 1500);
                assert!(start_text.contains("Bắt đầu spam 5 lần"));
            }
            _ => panic!("mong StartSpamJob, got {step:?}"),
        }
    }

    #[test]
    fn spam_plan_bao_dang_chay() {
        let (_guard, dir) = write_spam_dir();
        let step = spam_plan(&args(&["1234567890"]), &[], "/", &dir, true);
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Spam đang chạy")),
            _ => panic!("mong Reply đang chạy, got {step:?}"),
        }
    }

    // ---------- spamsticker ----------
    #[test]
    fn parse_sticker_times_giong_js() {
        assert_eq!(parse_sticker_times(None), (100, "100".to_string()));
        assert_eq!(parse_sticker_times(Some(0)), (0, "∞ (tới khi off)".to_string()));
        assert_eq!(parse_sticker_times(Some(5)), (5, "5".to_string()));
        assert_eq!(parse_sticker_times(Some(600)), (500, "500".to_string()));
        assert_eq!(parse_sticker_times(Some(-3)), (100, "100".to_string()));
    }

    #[test]
    fn is_effect_sticker_giong_js() {
        assert!(is_effect_sticker(Some(3), 0));
        assert!(!is_effect_sticker(Some(0), 1));
        assert!(is_effect_sticker(None, 1)); // fallback theo type
        assert!(!is_effect_sticker(None, 0));
    }

    #[test]
    fn extract_stickers_nhieu_shape() {
        let v: Value = serde_json::json!({"data": {"items": [{"id": "1"}]}});
        assert_eq!(extract_stickers(&v).len(), 1);
        let v: Value = serde_json::json!([{"id": "1"}, {"id": "2"}]);
        assert_eq!(extract_stickers(&v).len(), 2);
        let v: Value = serde_json::json!({"stickers": []});
        assert!(extract_stickers(&v).is_empty());
    }

    #[test]
    fn spamsticker_plan_usage_va_off() {
        let step = spamsticker_plan(&[], "/", false, None);
        match step {
            AutoStep::Reply(t) => assert!(t.starts_with("⚠️ Cách dùng:")),
            _ => panic!("mong Reply usage, got {step:?}"),
        }
        let step = spamsticker_plan(&args(&["off"]), "/", false, None);
        assert!(matches!(step, AutoStep::StopStickerJob));
    }

    #[test]
    fn spamsticker_plan_list_khi_chua_nap() {
        let step = spamsticker_plan(&args(&["list"]), "/", false, None);
        match step {
            AutoStep::Reply(t) => {
                assert!(t.contains("0 sticker"));
                assert!(t.contains("cần nạp lại"));
                assert!(t.contains("(chưa nạp)"));
            }
            _ => panic!("mong Reply stats, got {step:?}"),
        }
    }

    #[test]
    fn spamsticker_start_with_pool_ok_va_rong() {
        let pool = vec![StickerRef {
            id: "1".to_string(),
            cate_id: "abc".to_string(),
            type_: 1,
            effect_id: 5,
        }];
        let step = spamsticker_start_with_pool(&pool, Some(0), "/");
        match step {
            AutoStep::StartStickerJob {
                times, times_text, ..
            } => {
                assert_eq!(times, 0);
                assert_eq!(times_text, "∞ (tới khi off)");
            }
            _ => panic!("mong StartStickerJob, got {step:?}"),
        }
        let step = spamsticker_start_with_pool(&[], Some(5), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Kho sticker rỗng")),
            _ => panic!("mong Reply kho rỗng, got {step:?}"),
        }
    }

    // ---------- stk ----------
    #[test]
    fn parse_stk_args_giong_js() {
        let a = parse_stk_args(&[]);
        assert!(a.menu && a.decoration_id.is_none() && a.error.is_none());
        let a = parse_stk_args(&args(&["menu"]));
        assert!(a.menu);
        // Số trần là SAI CÚ PHÁP (user chốt 2026-11-28): chỉ còn
        // `/stk dis <số>` mới ghép khung được.
        let a = parse_stk_args(&args(&["12"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        assert!(a.error.as_deref().unwrap().contains("/stk dis"));
        assert!(a.decoration_id.is_none());
        let a = parse_stk_args(&args(&["0"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        let a = parse_stk_args(&args(&["201"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        // `dis` trần → bảng mục (không còn là lỗi như bản cũ).
        let a = parse_stk_args(&args(&["dis"]));
        assert!(a.menu && a.error.is_none());
        // `dis <số>` → ghép khung; `dis muc <m> [trang]` → chi tiết mục.
        let a = parse_stk_args(&args(&["dis", "12"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["dis", "muc", "1"]));
        assert_eq!(a.category_id, Some(1));
        assert_eq!(a.category_page, 1);
        let a = parse_stk_args(&args(&["dis", "muc", "3", "2"]));
        assert_eq!(a.category_id, Some(3));
        assert_eq!(a.category_page, 2);
        let a = parse_stk_args(&args(&["dis", "muc", "12"]));
        assert!(a.error.as_deref().unwrap().contains("không tồn tại"));
        let a = parse_stk_args(&args(&["dis", "muc"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        let a = parse_stk_args(&args(&["dis", "999"]));
        assert!(a.error.as_deref().unwrap().contains("không tồn tại"));
        let a = parse_stk_args(&args(&["12", "34"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        let a = parse_stk_args(&args(&["abc"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        // `gif <số>` → xuất GIF động (song song với `dis`).
        let a = parse_stk_args(&args(&["gif", "12"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.gif && !a.tagged);
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["gif"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        let a = parse_stk_args(&args(&["gif", "999"]));
        assert!(a.gif);
        assert!(a.error.as_deref().unwrap().contains("không tồn tại"));
        let a = parse_stk_args(&args(&["gif", "abc"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        // `dis <số> @người` → ghép lên avatar người được tag (tên có
        // khoảng trắng tách thành nhiều token vẫn nhận).
        let a = parse_stk_args(&args(&["dis", "12", "@An"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.tagged && !a.gif);
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["dis", "12", "@Nguyễn", "Văn", "A"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.tagged);
        let a = parse_stk_args(&args(&["dis", "12", "An"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
        let a = parse_stk_args(&args(&["dis", "12", "@"]));
        assert!(a.error.as_deref().unwrap().contains("Cú pháp:"));
    }

    #[test]
    fn stk_plan_gif_va_tag() {
        let step = stk_plan(&args(&["gif", "12"]), "/");
        assert!(matches!(step, AutoStep::ProcessStkGif { decoration_id: 12 }));
        // `dis <n> @người` vẫn đi đường sticker thường (router resolve
        // uid được tag từ mentions thật).
        let step = stk_plan(&args(&["dis", "12", "@An"]), "/");
        assert!(matches!(step, AutoStep::ProcessStk { decoration_id: 12 }));
        // Help text ghi đúng 2 cú pháp mới.
        let help = stk_help_text("/");
        assert!(help.contains("/stk dis <1-"), "got: {help}");
        assert!(help.contains("@người"), "got: {help}");
        assert!(help.contains("/stk gif <số>"), "got: {help}");
        // Phần liệt kê lệnh mới: đúng 2 dòng, mỗi dòng 1 lệnh + mô tả.
        assert!(
            help.contains("/stk dis <số> @người — ghép khung lên avatar người được tag"),
            "got: {help}"
        );
        assert!(
            help.contains("/stk gif <số> — xuất file GIF động thay vì sticker WebP"),
            "got: {help}"
        );
        // Text kèm bảng mục (`/stk` trần) cũng liệt kê đúng 2 dòng đó.
        let table = stk_category_table_text("@Quang");
        assert!(
            table.contains("/stk dis <số> @người — ghép khung lên avatar người được tag"),
            "got: {table}"
        );
        assert!(
            table.contains("/stk gif <số> — xuất file GIF động thay vì sticker WebP"),
            "got: {table}"
        );
        // Hồi quy audit 2026-12-03: 2 khối "Lệnh mới" trùng tiêu đề
        // đã gộp — mỗi text chỉ còn đúng 1 lần "Lệnh mới".
        assert_eq!(help.matches("Lệnh mới").count(), 1, "got: {help}");
        assert_eq!(table.matches("Lệnh mới").count(), 1, "got: {table}");
    }

    #[test]
    fn parse_stk_args_nhay() {
        // `/stk nhay <số>` → decoration_id + cờ nhay, không phải dis.
        let a = parse_stk_args(&args(&["nhay", "12"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.nhay);
        assert!(a.error.is_none());
        // Số ngoài khoảng → lỗi "không tồn tại" Y HỆT `dis`.
        let a = parse_stk_args(&args(&["nhay", "999"]));
        assert!(a.nhay);
        assert!(a.error.as_deref().unwrap().contains("không tồn tại"));
        // Thiếu số / thừa token / không phải số → lỗi cú pháp.
        for bad in [&["nhay"][..], &["nhay", "12", "34"][..], &["nhay", "abc"][..]] {
            let a = parse_stk_args(&args(bad));
            assert!(a.error.as_deref().unwrap().contains("Cú pháp:"), "got: {a:?}");
            assert!(a.decoration_id.is_none());
        }
        // `dis` không bị lẫn cờ nhay.
        let a = parse_stk_args(&args(&["dis", "12"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(!a.nhay);
        // `stk_plan` route nhay sang ProcessStkNhay, dis giữ nguyên.
        let step = stk_plan(&args(&["nhay", "12"]), "/");
        assert!(matches!(step, AutoStep::ProcessStkNhay { decoration_id: 12 }));
        let step = stk_plan(&args(&["nhay", "999"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("không tồn tại"), "got: {t}"),
            _ => panic!("mong Reply lỗi khung không tồn tại, got {step:?}"),
        }
        // Text SUCCESS nhay: tag + JOHNTRAN ngay dưới tag + số khung.
        let t = stk_nhay_success_text("@Quang", "Angry - Tức giận", 12);
        assert!(t.starts_with("@Quang\nJOHNTRAN\nSUCCESS\n"));
        assert!(t.contains("nhấp nháy #12"));
        assert!(t.contains("[Angry - Tức giận]"));
        // Help + bảng mục liệt kê đúng 1 dòng nhay.
        assert!(stk_help_text("/").contains("/stk nhay <1-"));
        assert!(stk_category_table_text("@Quang").contains("stk nhay <số_khung>"));
    }

    #[test]
    fn parse_stk_args_to_nho_xoay() {
        // `/stk to <số>` → scale 1.25; `/stk nhỏ <số>` → scale 0.8
        // (cả dạng không dấu "nho").
        let a = parse_stk_args(&args(&["to", "12"]));
        assert_eq!(a.decoration_id, Some(12));
        assert_eq!(a.scale, Some(1.25));
        assert!(a.rotate_degrees.is_none() && a.error.is_none());
        let a = parse_stk_args(&args(&["nhỏ", "12"]));
        assert_eq!(a.scale, Some(0.8));
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["nho", "12"]));
        assert_eq!(a.scale, Some(0.8));
        // `@người` được nhận như `dis` (router resolve uid thật).
        let a = parse_stk_args(&args(&["to", "12", "@An"]));
        assert_eq!(a.decoration_id, Some(12));
        assert!(a.tagged && a.error.is_none());
        let a = parse_stk_args(&args(&["xoay", "12", "15", "@An"]));
        assert_eq!(a.decoration_id, Some(12));
        assert_eq!(a.rotate_degrees, Some(15.0));
        assert!(a.tagged && a.error.is_none());
        // `/stk xoay <số> <độ>`: chấp nhận âm + thập phân, biên
        // -180/180; ngoài khoảng → lỗi cú pháp.
        let a = parse_stk_args(&args(&["xoay", "12", "-20"]));
        assert_eq!(a.rotate_degrees, Some(-20.0));
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["xoay", "12", "180"]));
        assert!(a.error.is_none());
        let a = parse_stk_args(&args(&["xoay", "12", "-180"]));
        assert!(a.error.is_none());
        for bad in [
            &["xoay", "12", "181"][..],
            &["xoay", "12", "-181"][..],
            &["xoay", "12", "abc"][..],
            &["xoay", "12"][..],
            &["xoay", "12", "15", "x"][..],
            &["to"][..],
            &["to", "12", "34"][..],
            &["to", "abc"][..],
            &["nhỏ", "12", "An"][..],
        ] {
            let a = parse_stk_args(&args(bad));
            assert!(a.error.as_deref().unwrap().contains("Cú pháp:"), "got: {a:?}");
        }
        // Số khung ngoài khoảng → lỗi "không tồn tại" Y HỆT `dis`.
        for bad in [&["to", "999"][..], &["nhỏ", "999"][..], &["xoay", "999", "15"][..]] {
            let a = parse_stk_args(&args(bad));
            assert!(a.error.as_deref().unwrap().contains("không tồn tại"), "got: {a:?}");
            assert_eq!(a.decoration_id, Some(999));
        }
        // `stk_plan` route cả 3 sang ProcessStkTransform, `dis`
        // giữ nguyên đường thường; khung không tồn tại → Reply lỗi.
        let step = stk_plan(&args(&["to", "12"]), "/");
        assert!(matches!(
            step,
            AutoStep::ProcessStkTransform { decoration_id: 12, scale, rotate_degrees }
                if (scale - 1.25).abs() < f32::EPSILON && rotate_degrees == 0.0
        ));
        let step = stk_plan(&args(&["nhỏ", "12"]), "/");
        assert!(matches!(
            step,
            AutoStep::ProcessStkTransform { decoration_id: 12, scale, rotate_degrees }
                if (scale - 0.8).abs() < f32::EPSILON && rotate_degrees == 0.0
        ));
        let step = stk_plan(&args(&["xoay", "12", "-20"]), "/");
        assert!(matches!(
            step,
            AutoStep::ProcessStkTransform { decoration_id: 12, scale, rotate_degrees }
                if scale == 1.0 && rotate_degrees == -20.0
        ));
        let step = stk_plan(&args(&["xoay", "12", "200"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Cú pháp:"), "got: {t}"),
            _ => panic!("mong Reply lỗi cú pháp, got {step:?}"),
        }
        let step = stk_plan(&args(&["to", "999"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("không tồn tại"), "got: {t}"),
            _ => panic!("mong Reply lỗi khung không tồn tại, got {step:?}"),
        }
        // Ghi chú SUCCESS: to +25%, nhỏ -20%, xoay kèm độ.
        assert_eq!(
            stk_transform_success_note(1.25, 0.0),
            "🔍 Khung to hơn 25%"
        );
        assert_eq!(
            stk_transform_success_note(0.8, 0.0),
            "🔍 Khung nhỏ hơn 20%"
        );
        assert_eq!(
            stk_transform_success_note(1.0, 15.0),
            "🔄 Khung xoay 15°"
        );
        assert_eq!(stk_transform_success_note(1.0, 0.0), "");
        // Help + bảng mục liệt kê đủ 3 dòng mới.
        let help = stk_help_text("/");
        assert!(help.contains("/stk to <số> — khung to hơn 25%"), "got: {help}");
        assert!(help.contains("/stk nhỏ <số> — khung nhỏ hơn 20%"), "got: {help}");
        assert!(help.contains("/stk xoay <số> <độ> — xoay khung quanh tâm (-180..180)"), "got: {help}");
        let table = stk_category_table_text("@Quang");
        assert!(table.contains("/stk to <số> — khung to hơn 25%"), "got: {table}");
        assert!(table.contains("/stk nhỏ <số> — khung nhỏ hơn 20%"), "got: {table}");
        assert!(table.contains("/stk xoay <số> <độ> — xoay khung quanh tâm (-180..180)"), "got: {table}");
    }

    #[test]
    fn stk_categories_du_11_muc_bao_tron_188_khung() {
        assert_eq!(STK_CATEGORIES.len(), 11);
        assert_eq!(STK_TOTAL_FRAMES, 168);
        assert_eq!(STK_PREMIUM_TOTAL_FRAMES, 20);
        // Dedup trùng màu 2026-12-05: catalog tĩnh 200 → 170 khung đợt 1,
        // 170 → 168 khung đợt 2 (xoá Shocked Green + In Love Blue);
        // các mục 1–10 liên tiếp, không chồng, nhưng KÍCH THƯỚC KHÁC
        // NHAU theo chủ đề; giữa mục 10 (hết 168) và Premium (201)
        // có khoảng trống 169–200 (id trống, không dùng).
        let want: &[(u32, u32)] = &[
            (1, 24),
            (25, 36),
            (37, 44),
            (45, 62),
            (63, 69),
            (70, 79),
            (80, 121),
            (122, 131),
            (132, 151),
            (152, 168),
            (201, 220),
        ];
        let mut next = 1u32;
        for (c, &(first, last)) in STK_CATEGORIES.iter().zip(want.iter()) {
            assert_eq!(c.first_frame, first, "mục {} first sai", c.id);
            assert_eq!(c.last_frame, last, "mục {} last sai", c.id);
            if c.id <= 10 {
                assert_eq!(c.first_frame, next);
                next = c.last_frame + 1;
            }
            assert!(!c.name.is_empty() && !c.icon.is_empty());
        }
        assert_eq!(next, 169);
        assert_eq!(STK_CATEGORIES[10].first_frame, 201);
        // Mỗi khung thuộc đúng 1 mục; tên mục 1 + mục 10 đúng mẫu user.
        for id in (1..=168u32).chain(201..=220u32) {
            assert!(stk_category_of(id).is_some(), "khung #{id} thiếu mục");
        }
        assert!(stk_category_of(0).is_none());
        assert!(stk_category_of(169).is_none());
        assert!(stk_category_of(170).is_none());
        assert!(stk_category_of(200).is_none());
        assert!(stk_category_of(221).is_none());
        assert_eq!(stk_category(1).unwrap().name, "Anime & Biểu Cảm");
        assert_eq!(stk_category(10).unwrap().name, "Động Vật & Mùa Hè");
        assert_eq!(stk_category(11).unwrap().name, "Premium");
        assert_eq!(stk_category(12), None);
        assert_eq!(stk_frames_in_category(1).len(), 24);
        assert_eq!(stk_frames_in_category(1).first().unwrap().id, 1);
        assert_eq!(stk_frames_in_category(1).last().unwrap().id, 24);
        assert_eq!(stk_frames_in_category(7).len(), 42);
        assert_eq!(stk_frames_in_category(7).first().unwrap().id, 80);
        assert_eq!(stk_frames_in_category(7).last().unwrap().id, 121);
        assert_eq!(stk_frames_in_category(10).len(), 17);
        assert_eq!(stk_frames_in_category(10).first().unwrap().id, 152);
        assert_eq!(stk_frames_in_category(10).last().unwrap().id, 168);
        assert_eq!(stk_frames_in_category(11).len(), 20);
        assert_eq!(stk_frames_in_category(11).first().unwrap().id, 201);
        assert_eq!(stk_frames_in_category(11).last().unwrap().id, 220);
        assert!(stk_frames_in_category(99).is_empty());
        // Ví dụ tên khung lấy từ tên Việt thật trong catalog.
        let ex = stk_category_examples(1);
        assert!(ex.contains("Tai mèo") && ex.contains("Tức giận"));
        // Text bảng mục đúng mẫu user chốt, số theo thực tế.
        let t = stk_category_table_text("@Quang");
        assert!(t.starts_with("@Quang ✨ BẢNG MỤC KHUNG AVATAR DISCORD (188 KHUNG) ✨"));
        assert!(t.contains("stk dis muc <1-11>"));
        assert!(t.contains("stk dis muc 1 (xem Mục 1 Anime & Biểu Cảm)"));
        assert!(t.contains("stk dis <số_khung> (Ví dụ: stk dis 1)"));
        // Phần liệt kê lệnh mới (user chốt 11:39): 4 dòng, mỗi dòng 1 lệnh.
        assert!(t.contains("/stk random — ghép khung ngẫu nhiên"));
        assert!(t.contains("/stk random mau — đổi màu khung ngẫu nhiên (bật/tắt: /stk random mau on|off)"));
        assert!(t.contains("/stk đôi @người — ghép 2 avatar vào 1 khung"));
        assert!(t.contains("/stk top — khung dùng nhiều nhất tuần"));
        assert!(!t.contains("708") && !t.contains("1-36"));
    }

    #[test]
    fn stk_decoration_tra_dung_khung() {
        let d = stk_decoration(1).expect("khung 1 phải có");
        assert_eq!(d.id, 1);
        assert_eq!(d.name, "Angry");
        assert_eq!(d.file, "1_a_3c97a2d37f433a7913a1c7b7a735d000.png");
        assert!(stk_decoration(168).is_some());
        assert!(stk_decoration(171).is_none());
        assert!(stk_decoration(200).is_none());
        // 201–220: khung Premium tĩnh (CDN Discord).
        assert_eq!(stk_decoration(201).map(|d| d.name), Some("Starlight Bundle"));
        assert!(stk_decoration(220).is_some());
        assert!(stk_decoration(221).is_none());
        assert!(stk_decoration(0).is_none());
        assert_eq!(STK_CATALOG.len(), 168);
    }

    #[test]
    fn stk_renumber_theo_muc_song_anh_va_giu_file() {
        // Bảng dedup 2026-12-05: 200 id cũ (1–200) → 170 id mới;
        // khung giữ lại map 1:1, khung trùng màu đã xoá map về id mới
        // của khung gốc cùng nhóm (để migrate đếm top dồn về gốc).
        // Premium 201–220 ngoài bảng.
        assert_eq!(STK_FRAME_ID_RENUMBER.len(), 200);
        let mut olds: Vec<u32> = STK_FRAME_ID_RENUMBER.iter().map(|&(o, _)| o).collect();
        olds.sort_unstable();
        assert_eq!(olds, (1..=200u32).collect::<Vec<_>>());
        let mut news: Vec<u32> = STK_FRAME_ID_RENUMBER.iter().map(|&(_, n)| n).collect();
        news.sort_unstable();
        news.dedup();
        assert_eq!(news, (1..=170u32).collect::<Vec<_>>());
        assert_eq!(stk_renumber_frame_id(201), None);
        assert_eq!(stk_renumber_frame_id(221), None);
        assert_eq!(stk_renumber_frame_id(0), None);
        // Điểm neo: khung giữ lại map đúng id mới; khung xoá map về gốc.
        assert_eq!(stk_renumber_frame_id(1), Some(1));
        assert_eq!(stk_renumber_frame_id(15), Some(1)); // Angry (Pink) → Angry
        assert_eq!(stk_renumber_frame_id(16), Some(1)); // Angry (Yellow) → Angry
        assert_eq!(stk_renumber_frame_id(89), Some(65)); // Ki Energy
        assert_eq!(stk_renumber_frame_id(96), Some(65)); // Ki Energy (Fuchsia) → Ki Energy
        assert_eq!(stk_renumber_frame_id(193), Some(163)); // Mochi Bunny (Blue) → Mochi Bunny (Pink)
        assert_eq!(stk_renumber_frame_id(200), Some(170));
        assert_eq!(stk_renumber_frame_id(170), Some(141)); // Lover Girl Autumn
        assert_eq!(stk_renumber_frame_id(35), Some(20)); // Shenron
        // Tra theo id mới ra đúng khung cũ (name/vi/file không đổi).
        assert_eq!(stk_decoration(63).unwrap().name, "Ki Energy");
        assert_eq!(stk_decoration(63).unwrap().file, "4_a_f3af281c65cf0cf590e9e1f59e9c6cf6.png");
        assert_eq!(stk_decoration(81).unwrap().name, "Hologram Dragon");
        assert_eq!(stk_decoration(18).unwrap().name, "Shenron");
        assert_eq!(stk_decoration(152).unwrap().name, "Derpy Frog");
        assert_eq!(stk_decoration(131).unwrap().name, "Timekeeper's Clock");
        assert_eq!(stk_decoration(139).unwrap().name, "Lover Girl Autumn");
        assert_eq!(stk_decoration(168).unwrap().name, "Jelly Bear");
        // URL khung tĩnh vẫn theo tên file cũ (tải được từ GitHub raw).
        assert!(
            stk_frame_url(63).unwrap().ends_with("/4_a_f3af281c65cf0cf590e9e1f59e9c6cf6.png"),
            "url khung 65 sai"
        );
        // Bảng mục báo breaking change rõ ràng.
        let t = stk_category_table_text("@Quang");
        assert!(t.contains("Đã xoá khung trùng màu"), "got: {t}");
        assert!(t.contains("số /stk dis <n> đã đổi"), "got: {t}");
    }

    #[test]
    fn stk_migrate_top_counts_v1_roi_dedup_don_ve_goc() {
        use std::collections::HashMap;
        // V1: id gốc pre-renumber -> id sau renumber 2026-12-03.
        let mut c: HashMap<u32, u64> = HashMap::new();
        c.insert(4, 2); // Ki Energy (gốc 4 -> 89)
        c.insert(170, 1); // Shenron (gốc 170 -> 35)
        c.insert(201, 7); // Premium giữ nguyên
        let m1 = stk_migrate_top_counts_v1(&c);
        assert_eq!(m1.get(&89), Some(&2));
        assert_eq!(m1.get(&35), Some(&1));
        assert_eq!(m1.get(&201), Some(&7));
        // Dedup: bản màu dồn về khung gốc (cộng dồn), Premium giữ nguyên.
        let mut c2: HashMap<u32, u64> = HashMap::new();
        c2.insert(15, 2); // Angry (Pink)
        c2.insert(1, 3); // Angry
        c2.insert(89, 1); // Ki Energy -> 65
        c2.insert(193, 4); // Mochi Bunny (Blue)
        c2.insert(192, 1); // Mochi Bunny (Pink) -> 163
        c2.insert(201, 7);
        let m2 = stk_migrate_top_counts(&c2);
        assert_eq!(m2.get(&1), Some(&5));
        assert_eq!(m2.get(&65), Some(&1));
        assert_eq!(m2.get(&163), Some(&5));
        assert_eq!(m2.get(&201), Some(&7));
        // Chuỗi đầy đủ: gốc 4 -> 89 -> 65; gốc 73 (Angry Pink pre-renumber)
        // -> 15 -> 1.
        let m3 = stk_migrate_top_counts(&stk_migrate_top_counts_v1(&{
            let mut c3: HashMap<u32, u64> = HashMap::new();
            c3.insert(4, 2);
            c3.insert(73, 3);
            c3
        }));
        assert_eq!(m3.get(&65), Some(&2));
        assert_eq!(m3.get(&1), Some(&3));
        // Bảng V1 còn nguyên 200 mục song ánh (phục vụ migrate key cũ).
        assert_eq!(STK_FRAME_ID_RENUMBER_V1_20231203.len(), 200);
        assert_eq!(stk_renumber_frame_id_v1(4), Some(89));
        assert_eq!(stk_renumber_frame_id_v1(201), None);
    }

    #[test]
    fn stk_migrate_top_counts_doi_id_cu_sang_moi() {
        let counts: std::collections::HashMap<u32, u64> =
            [(89u32, 5u64), (112, 3), (201, 7), (250, 2)]
                .iter()
                .cloned()
                .collect();
        let out = stk_migrate_top_counts(&counts);
        // Tĩnh đổi theo bảng dedup (id sau renumber 2026-12-03 -> id mới);
        // Premium (201) + overlay (250) giữ nguyên.
        assert_eq!(out.get(&65), Some(&5)); // Ki Energy 89 -> 65
        assert_eq!(out.get(&83), Some(&3)); // Hologram Dragon 112 -> 83
        assert_eq!(out.get(&201), Some(&7));
        assert_eq!(out.get(&250), Some(&2));
        assert_eq!(out.len(), 4);
        assert!(out.get(&89).is_none() && out.get(&112).is_none());
    }

    #[test]
    fn stk_migrate_top_counts_v2_don_ve_goc_dot2() {
        use std::collections::HashMap;
        // Dedup đợt 2 2026-12-05: id đợt 1 (1–170) -> id mới (1–168);
        // 2 khung xoá dồn về khung gốc (cộng dồn), Premium + overlay giữ nguyên.
        let mut c: HashMap<u32, u64> = HashMap::new();
        c.insert(16, 5); // Shocked (Green) -> Shocked Pulse 8
        c.insert(8, 2); // Shocked Pulse
        c.insert(17, 3); // In Love (Blue) -> In Love Hearts 7
        c.insert(7, 1); // In Love Hearts
        c.insert(18, 4); // In Tears -> 16
        c.insert(170, 1); // Jelly Bear -> 168
        c.insert(201, 7); // Premium giữ nguyên
        c.insert(250, 2); // overlay giữ nguyên
        let m = stk_migrate_top_counts_v2(&c);
        assert_eq!(m.get(&8), Some(&7));
        assert_eq!(m.get(&7), Some(&4));
        assert_eq!(m.get(&16), Some(&4));
        assert_eq!(m.get(&168), Some(&1));
        assert_eq!(m.get(&201), Some(&7));
        assert_eq!(m.get(&250), Some(&2));
        assert_eq!(m.len(), 6);
        assert!(m.get(&17).is_none() && m.get(&170).is_none());
        // Bảng V2 đủ 170 mục, phủ id mới 1–168 (7, 8 trúng 2 lần do dồn).
        assert_eq!(STK_FRAME_ID_RENUMBER_V2.len(), 170);
        let mut olds: Vec<u32> = STK_FRAME_ID_RENUMBER_V2.iter().map(|&(o, _)| o).collect();
        olds.sort_unstable();
        assert_eq!(olds, (1..=170u32).collect::<Vec<_>>());
        let mut news: Vec<u32> = STK_FRAME_ID_RENUMBER_V2.iter().map(|&(_, n)| n).collect();
        news.sort_unstable();
        news.dedup();
        assert_eq!(news, (1..=168u32).collect::<Vec<_>>());
        assert_eq!(stk_renumber_frame_id_v2(16), Some(8));
        assert_eq!(stk_renumber_frame_id_v2(17), Some(7));
        assert_eq!(stk_renumber_frame_id_v2(18), Some(16));
        assert_eq!(stk_renumber_frame_id_v2(170), Some(168));
        assert_eq!(stk_renumber_frame_id_v2(201), None);
        assert_eq!(stk_renumber_frame_id_v2(0), None);
        // Chuỗi đầy đủ: v1 -> dedup đợt 1 -> dedup đợt 2.
        // Gốc 73 (Angry Pink pre-renumber) -> 15 -> 1 -> 1.
        let m3 = stk_migrate_top_counts_v2(&stk_migrate_top_counts(&stk_migrate_top_counts_v1(&{
            let mut c3: HashMap<u32, u64> = HashMap::new();
            c3.insert(73, 3);
            c3
        })));
        assert_eq!(m3.get(&1), Some(&3));
        // Gốc 84 (In Love Blue pre-renumber) -> 25 -> 17 -> 7.
        let m4 = stk_migrate_top_counts_v2(&stk_migrate_top_counts(&stk_migrate_top_counts_v1(&{
            let mut c4: HashMap<u32, u64> = HashMap::new();
            c4.insert(84, 2);
            c4
        })));
        assert_eq!(m4.get(&7), Some(&2));
    }

    #[test]
    fn migrate_stk_overlay_ids_xep_theo_muc_roi_gan_221() {
        // Overlay cũ: id 230 (mục 3), 221 (mục 1), 240 (mục mới 12),
        // 225 (mục 1) — xếp theo (mục, id cũ) rồi gán 221+; file đổi
        // tiền tố id theo; lần 2 không đổi nữa (idempotent).
        let mut frames = vec![
            StkOverlayFrame {
                id: 230,
                name: "C".to_string(),
                vi: "C".to_string(),
                file: "230_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png".to_string(),
                icon: "✨".to_string(),
                url: "https://x/230".to_string(),
                category_id: 3,
            },
            StkOverlayFrame {
                id: 221,
                name: "A".to_string(),
                vi: "A".to_string(),
                file: "221_a_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png".to_string(),
                icon: "✨".to_string(),
                url: "https://x/221".to_string(),
                category_id: 1,
            },
            StkOverlayFrame {
                id: 240,
                name: "D".to_string(),
                vi: "D".to_string(),
                file: "240_a_cccccccccccccccccccccccccccccccc.png".to_string(),
                icon: "✨".to_string(),
                url: "https://x/240".to_string(),
                category_id: 12,
            },
            StkOverlayFrame {
                id: 225,
                name: "B".to_string(),
                vi: "B".to_string(),
                file: "225_a_dddddddddddddddddddddddddddddddd.png".to_string(),
                icon: "✨".to_string(),
                url: "https://x/225".to_string(),
                category_id: 1,
            },
        ];
        assert!(migrate_stk_overlay_ids(&mut frames));
        // Mục 1 trước: A (cũ 221) → 221, B (cũ 225) → 222; mục 3: C → 223;
        // mục mới 12 cuối: D → 224.
        assert_eq!(frames[0].id, 221);
        assert_eq!(frames[0].name, "A");
        assert_eq!(frames[1].id, 222);
        assert_eq!(frames[1].name, "B");
        assert_eq!(frames[1].file, "222_a_dddddddddddddddddddddddddddddddd.png");
        assert_eq!(frames[2].id, 223);
        assert_eq!(frames[2].name, "C");
        assert_eq!(frames[2].file, "223_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png");
        assert_eq!(frames[3].id, 224);
        assert_eq!(frames[3].name, "D");
        assert!(!migrate_stk_overlay_ids(&mut frames), "lần 2 phải không đổi");
        assert_eq!(frames[0].id, 221);
        assert_eq!(frames[3].id, 224);
    }

    #[test]
    fn stk_catalog_ten_file_theo_mau_va_ten_chuan_discord() {
        // Renumber theo mục 2026-12-03 + dedup 2026-12-05: tên file GIỮ
        // NGUYÊN id gốc pre-renumber (URL GitHub raw theo tên file cũ vẫn
        // tải được) — mẫu tên file là `{id_cũ}_...png`; khung hash thì
        // `{id_cũ}_a_{hash32}.png`. Id mới = vị trí trong catalog (không
        // lệch, không trùng tên/file). Tiền tố file tra 3 bước: bảng
        // dedup đợt 2 (id mới -> id đợt 1), bảng dedup đợt 1 (id đợt 1
        // -> id sau renumber), rồi bảng V1 (id sau renumber -> id gốc).
        let mut names = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        for d in STK_CATALOG.iter() {
            // Dedup đợt 2: id mới -> id đợt 1 (bảng V2) rồi mới theo
            // chuỗi cũ (đợt 1 -> sau renumber -> gốc).
            let dedup1_id = STK_FRAME_ID_RENUMBER_V2
                .iter()
                .find(|&&(_, new)| new == d.id)
                .map(|&(old, _)| old)
                .expect("khung tĩnh phải có trong bảng dedup đợt 2");
            let cur_id = STK_FRAME_ID_RENUMBER
                .iter()
                .find(|&&(_, new)| new == dedup1_id)
                .map(|&(old, _)| old)
                .expect("khung tĩnh phải có trong bảng dedup");
            let old_id = STK_FRAME_ID_RENUMBER_V1_20231203
                .iter()
                .find(|&&(_, new)| new == cur_id)
                .map(|&(old, _)| old)
                .expect("khung tĩnh phải có trong bảng renumber V1");
            assert!(
                d.file.starts_with(&format!("{old_id}_")),
                "khung #{} (sau renumber #{}, gốc #{}) file sai mẫu: {}",
                d.id,
                cur_id,
                old_id,
                d.file
            );
            assert!(names.insert(d.name), "trùng tên: {}", d.name);
            assert!(files.insert(d.file), "trùng file: {}", d.file);
            if let Some(rest) = d.file.strip_prefix(&format!("{old_id}_a_")) {
                let seg = rest.strip_suffix(".png").unwrap();
                if seg.len() == 32 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
                    // Dạng hash Discord: `{id_cũ}_a_{hash32}.png` — đúng mẫu.
                } else {
                    // Dạng slug mà tên gốc bắt đầu bằng mạo từ "A":
                    // #139 (cũ #118) "A Real Fungi" -> `118_a_real_fungi.png`,
                    // #161 (cũ #185) "A Duck" -> `185_a_duck.png` — `a_` ở
                    // đây là mạo từ, KHÔNG phải tiền tố hash; slug phải
                    // snake_case.
                    assert!(
                        seg.chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                        "khung #{} slug sau `a_` không snake_case: {}",
                        d.id,
                        d.file
                    );
                }
            }
            assert_eq!(
                STK_CATALOG[(d.id - 1) as usize].id,
                d.id,
                "thứ tự catalog lệch ở id {}",
                d.id
            );
        }
        // Tên đã sửa theo tên gốc Discord trên elwey.fr (kiểm chứng 2026-12-02).
        // Id mới sau renumber: Viper Poison Cloud 32→118, Purple Magic
        // Portal 34→49, Lovestruck 41→57, Crimson Candlelight 42→58,
        // Bloodthirsty 43→59.
        // Dedup 2026-12-05: 118→89, 49→34, 57→42, 58→43, 59→44;
        // đợt 2: 89→87, 34→32, 42→40, 43→41, 44→42.
        assert_eq!(stk_decoration(87).unwrap().name, "Viper Poison Cloud");
        assert_eq!(stk_decoration(32).unwrap().name, "Purple Magic Portal");
        assert_eq!(stk_decoration(40).unwrap().name, "Lovestruck");
        assert_eq!(stk_decoration(41).unwrap().name, "Crimson Candlelight");
        assert_eq!(stk_decoration(42).unwrap().name, "Bloodthirsty");
        assert_eq!(stk_decoration(87).unwrap().vi, "Mây độc Viper");
        assert_eq!(stk_decoration(42).unwrap().vi, "Khát máu");
    }

    #[test]
    fn migrate_stk_overlay_filenames_doi_ten_file_cu() {
        let mut frames = vec![
            StkOverlayFrame {
                id: 201,
                name: "Jack Skellington (Base)".to_string(),
                vi: "Jack Skellington (Base)".to_string(),
                file: "a_e81e1e612b7f8e117aab78bd93a7b13f.png".to_string(),
                icon: "✨".to_string(),
                url: "https://cdn.discordapp.com/avatar-decoration-presets/a_e81e1e612b7f8e117aab78bd93a7b13f.png"
                    .to_string(),
                category_id: 1,
            },
            StkOverlayFrame {
                id: 202,
                name: "Arcane Rune".to_string(),
                vi: "Arcane Rune".to_string(),
                file: "202_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png".to_string(),
                icon: "✨".to_string(),
                url: "https://example.invalid/x.png".to_string(),
                category_id: 11,
            },
        ];
        assert!(migrate_stk_overlay_filenames(&mut frames));
        assert_eq!(
            frames[0].file,
            "201_a_e81e1e612b7f8e117aab78bd93a7b13f.png"
        );
        assert_eq!(
            frames[1].file,
            "202_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png"
        );
        // Chạy lại: không còn gì để đổi.
        assert!(!migrate_stk_overlay_filenames(&mut frames));
    }

    #[test]
    fn stk_premium_catalog_20_khung_cdn_discord() {
        assert_eq!(STK_PREMIUM_CATALOG.len(), 20);
        assert_eq!(STK_PREMIUM_FIRST_ID, 201);
        assert_eq!(STK_PREMIUM_LAST_ID, 220);
        // URL khung Premium đi CDN Discord gốc theo hash trong tên file.
        assert_eq!(
            stk_frame_url(201).as_deref(),
            Some("https://cdn.discordapp.com/avatar-decoration-presets/a_07a06a98a40f22c7f717fbb063eec0e3.png")
        );
        assert_eq!(
            stk_frame_url(220).as_deref(),
            Some("https://cdn.discordapp.com/avatar-decoration-presets/a_fff53c484a7da03e67af8ea73b777654.png")
        );
        // Không trùng catalog 168 (hash + tên chuẩn hoá) — /get dis sẽ
        // không tải lại các khung này.
        let (hashes, names) = stk_known_frame_keys();
        for d in STK_PREMIUM_CATALOG {
            let h = getdis::frame_hash_of_file(d.file).expect("khung Premium phải có hash");
            assert!(hashes.contains(&h), "thiếu hash {}", d.name);
            assert!(names.contains(&getdis::normalize_frame_key(d.name)));
        }
        // Ví dụ tên khung mục Premium lấy từ tên Việt thật.
        assert_eq!(
            stk_category_examples(11),
            "Gói Ánh Sao, Oogie Boogie, Jack Xương Khô, Thuốc của Sally, …"
        );
    }

    fn new_stk_frame(hash: &str, name: &str, category_id: u32, new_cat: &str) -> NewStkFrame {
        NewStkFrame {
            hash: hash.to_string(),
            name: name.to_string(),
            vi: name.to_string(),
            file: format!("a_{hash}.png"),
            icon: "✨".to_string(),
            url: format!("https://cdn.discordapp.com/avatar-decoration-presets/a_{hash}.png"),
            category_id,
            new_category_name: new_cat.to_string(),
            new_category_icon: "✨".to_string(),
        }
    }

    #[test]
    fn stk_overlay_gop_khung_moi_vao_muc_cu_va_tao_muc_moi() {
        let base = StkOverlay::default();
        // Khung trùng hash với khung 1 (Angry) → bỏ; trùng tên "Sakura"
        // (khung 11, không có hash) → bỏ; còn lại 2 khung mới.
        let (merged, result) = merge_stk_overlay_frames(
            &base,
            vec![
                new_stk_frame("3c97a2d37f433a7913a1c7b7a735d000", "Angry Copy", 1, ""),
                new_stk_frame("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "Sakura", 1, ""),
                new_stk_frame(
                    "e81e1e612b7f8e117aab78bd93a7b13f",
                    "Jack Skellington (Base)",
                    1,
                    "",
                ),
                new_stk_frame(
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "Arcane Rune",
                    0,
                    "Arcane",
                ),
            ],
        );
        assert_eq!(result.skipped, 2);
        assert_eq!(result.added.len(), 2);
        // Id gán liên tiếp từ 221 (sau catalog Premium 201–220); khung
        // vào mục cũ 1, khung kia tạo mục mới 12 (11 là mục Premium tĩnh).
        assert_eq!(result.added[0].id, 221);
        assert_eq!(result.added[0].category_id, 1);
        assert_eq!(result.added[1].id, 222);
        assert_eq!(result.added[1].category_id, 12);
        // Tên file về mẫu chuẩn `{id}_a_{hash}.png` (không giữ `a_{hash}.png`).
        assert_eq!(
            result.added[0].file,
            "221_a_e81e1e612b7f8e117aab78bd93a7b13f.png"
        );
        assert_eq!(
            result.added[1].file,
            "222_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png"
        );
        assert_eq!(result.new_categories.len(), 1);
        assert_eq!(result.new_categories[0].id, 12);
        assert_eq!(result.new_categories[0].name, "Arcane");
        assert_eq!(merged.frames.len(), 2);
        assert_eq!(merged.categories.len(), 1);
        // Gộp tiếp: khung đã có trong overlay → bỏ; khung cùng collection
        // "Arcane" dùng lại mục 12, không tạo mục mới.
        let (merged2, result2) = merge_stk_overlay_frames(
            &merged,
            vec![
                new_stk_frame(
                    "e81e1e612b7f8e117aab78bd93a7b13f",
                    "Jack Skellington (Base)",
                    1,
                    "",
                ),
                new_stk_frame(
                    "cccccccccccccccccccccccccccccccc",
                    "Arcane Sigil",
                    0,
                    "Arcane",
                ),
            ],
        );
        assert_eq!(result2.skipped, 1);
        assert_eq!(result2.added.len(), 1);
        assert_eq!(result2.added[0].id, 223);
        assert_eq!(result2.added[0].category_id, 12);
        assert!(result2.new_categories.is_empty());
        assert_eq!(merged2.frames.len(), 3);
        // Serialize/deserialize round-trip (định dạng file overlay).
        let text = serde_json::to_string(&merged2).expect("serialize overlay");
        let back: StkOverlay = serde_json::from_str(&text).expect("parse overlay");
        assert_eq!(back.frames.len(), 3);
        assert_eq!(back.categories.len(), 1);
    }

    #[test]
    fn stk_total_frames_dong_theo_overlay_trong() {
        // Môi trường test không có file overlay (CWD = crate dir) →
        // tổng động = 188 (168 tĩnh + 20 Premium). Mẹo: merge thuần
        // không chạm global nên test này chỉ khẳng định tổng = tĩnh +
        // Premium + số khung overlay đã gộp.
        assert_eq!(stk_total_frames(), 188);
        let (merged, _) = merge_stk_overlay_frames(
            &StkOverlay::default(),
            vec![
                new_stk_frame("dddddddddddddddddddddddddddddddd", "New One", 2, ""),
                new_stk_frame("eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "New Two", 0, "Fresh"),
            ],
        );
        assert_eq!(
            STK_CATALOG.len() + STK_PREMIUM_CATALOG.len() + merged.frames.len(),
            190
        );
    }

    #[test]
    fn stk_random_frame_id_khong_bao_gio_trung_id_khong_ton_tai() {
        // Hồi quy lỗi live 2026-12-03: random theo khoảng 1..=total
        // trúng #312 đã xóa khỏi overlay → "Không tìm thấy khung #312".
        // Overlay giả có lỗ (221, 223 — thiếu 222) + id 312: danh
        // sách thật không chứa 222, và 1000 lần pick chỉ trả id
        // trong danh sách.
        let frames = vec![
            StkOverlayFrame {
                id: 221,
                name: "A".to_string(),
                vi: String::new(),
                file: "221_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png".to_string(),
                icon: String::new(),
                url: String::new(),
                category_id: 11,
            },
            StkOverlayFrame {
                id: 223,
                name: "B".to_string(),
                vi: String::new(),
                file: "223_a_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png".to_string(),
                icon: String::new(),
                url: String::new(),
                category_id: 11,
            },
            StkOverlayFrame {
                id: 312,
                name: "C".to_string(),
                vi: String::new(),
                file: "312_a_cccccccccccccccccccccccccccccccc.png".to_string(),
                icon: String::new(),
                url: String::new(),
                category_id: 12,
            },
        ];
        let ids = stk_all_frame_ids_from(&frames);
        assert!(ids.contains(&221) && ids.contains(&223) && ids.contains(&312));
        assert!(!ids.contains(&222), "danh sách thật không được chứa id đã xóa 222");
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "danh sách phải tăng dần, không trùng");
        for _ in 0..1000 {
            let id = stk_pick_random_id(&ids);
            assert!(ids.contains(&id), "pick trúng id ngoài danh sách #{id}");
        }
        assert_eq!(stk_pick_random_id(&[]), 1, "danh sách rỗng → 1");
        // Tích hợp với catalog thật: mọi id trong danh sách đều tra
        // được khung, và 500 lần random thật không trúng id ảo.
        for id in stk_all_frame_ids() {
            assert!(stk_decoration(id).is_some(), "id {id} trong danh sách nhưng không tra được khung");
        }
        for _ in 0..500 {
            let id = stk_random_frame_id();
            assert!(stk_decoration(id).is_some(), "random trúng id không tồn tại #{id}");
        }
    }

    #[test]
    fn stk_translate_frame_name_dich_ten_moi_bang_von_tu_tinh() {
        // Hồi quy lỗi live 2026-12-03 (lỗi 5): /get dis gán
        // `vi = name` nên khung fetch về không có tên Việt.
        // Trùng tên tĩnh → `vi` tĩnh nguyên văn (kể cả bản dịch tự do).
        assert_eq!(
            stk_translate_frame_name("Midnight Witch Hat"),
            "Mũ phù thủy bóng đêm"
        );
        assert_eq!(
            stk_translate_frame_name("Radiating Energy"),
            "Hào quang tím"
        );
        // Không kèm hậu tố "(Base)" vẫn khớp tên tĩnh có hậu tố.
        assert_eq!(stk_translate_frame_name("Dark Moon"), "Trăng Tối");
        assert_eq!(
            stk_translate_frame_name("dark moon (base)"),
            "Trăng Tối"
        );
        // Khớp đủ tên trước khi bỏ hậu tố: "(Blood Moon)" không được
        // khớp nhầm sang "(Base)".
        assert_eq!(
            stk_translate_frame_name("Dark Moon (Blood Moon)"),
            "Trăng Máu"
        );
        // Không phân biệt hoa/thường.
        assert_eq!(
            stk_translate_frame_name("midnight witch hat"),
            "Mũ phù thủy bóng đêm"
        );
        // Tên mới, mọi từ đều biết → dịch từng từ + đảo thứ tự.
        assert_eq!(
            stk_translate_frame_name("Purple Witch Hat"),
            "Mũ phù thủy tím"
        );
        assert_eq!(stk_translate_frame_name("Snow Wolf"), "Sói tuyết");
        assert_eq!(
            stk_translate_frame_name("Magic Potion"),
            "Thuốc ma thuật"
        );
        // Từ chưa biết → dịch từng phần (đợt 2 2026-12-03, hồi quy
        // lỗi user báo 18:46 "khung mới thêm vẫn tên dài như cũ"):
        // từ nào biết thì dịch, từ chưa biết giữ nguyên văn.
        // Không dịch được từ nào mới giữ nguyên tên gốc.
        assert_eq!(stk_translate_frame_name("Zqxj Wobble"), "Zqxj Wobble");
        assert_eq!(
            stk_translate_frame_name("Zqxj Witch Hat"),
            "Mũ phù thủy Zqxj"
        );
        assert_eq!(
            stk_translate_frame_name("Mermaid Mirage Bundle"),
            "Gói ảo ảnh nàng tiên cá"
        );
        assert_eq!(
            stk_translate_frame_name("Yuji Itadori Bundle"),
            "Gói Yuji Itadori"
        );
        assert_eq!(
            stk_translate_frame_name("Mirage (Nightshade)"),
            "Ảo ảnh (bóng đêm)"
        );
        assert_eq!(
            stk_translate_frame_name("Crystal Ball (Purple)"),
            "Quả cầu pha lê (tím)"
        );
        assert_eq!(stk_translate_frame_name("Atsu's Mask"), "Mặt nạ Atsu");
        assert_eq!(
            stk_translate_frame_name("Jack Skellington (Base)"),
            "Jack Skellington (gốc)"
        );
        assert_eq!(
            stk_translate_frame_name("Koi Fish Bundle"),
            "Gói cá Koi"
        );
        assert_eq!(
            stk_translate_frame_name("Black Ops 7 Bundle"),
            // "đen" viết thường theo quy ước hàm: chỉ viết hoa chữ
            // đầu chuỗi ("Gói ảo ảnh nàng tiên cá"); "Black Ops" là
            // tên riêng game nhưng "black" là từ màu chung trong dict.
            "Gói đen Ops 7"
        );
        assert_eq!(
            stk_translate_frame_name("Cozy Post-It"),
            "Ấm cúng Post It"
        );
        assert_eq!(stk_translate_frame_name("Lofi Girl"), "Cô gái Lofi");
        // Tên có chữ không phải ASCII (vd "Kaïo") giữ nguyên văn.
        assert_eq!(
            stk_translate_frame_name("Mini Kaïo Shin"),
            "Mini Kaïo Shin"
        );
        // Tên đã là tiếng Việt → y nguyên (lũy đẳng).
        assert_eq!(
            stk_translate_frame_name("Mũ phù thủy bóng đêm"),
            "Mũ phù thủy bóng đêm"
        );
        assert_eq!(stk_translate_frame_name(""), "");
    }

    #[test]
    fn merge_stk_overlay_frames_dich_vi_ten_moi() {
        // Gộp khung mới kiểu /get dis (`vi` == tên Anh như router
        // truyền trước đây) → `vi` ra tiếng Việt, `name` giữ gốc.
        // "Dark Moon" khớp tên tĩnh "Dark Moon (Base)" khi bỏ hậu tố
        // nên lấy `vi` tĩnh nguyên văn; "Midnight Witch Hat" trùng
        // y hệt tên tĩnh nên merge bỏ qua (dedup) — không test ở đây.
        // Đợt 2: tên bundle mới (tên riêng + từ chưa biết) cũng phải
        // ra `vi` tiếng Việt ngay lúc thêm, không chờ backfill.
        let (merged, result) = merge_stk_overlay_frames(
            &StkOverlay::default(),
            vec![
                new_stk_frame(
                    "dddddddddddddddddddddddddddddddd",
                    "Dark Moon",
                    2,
                    "",
                ),
                new_stk_frame(
                    "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                    "Purple Witch Hat",
                    2,
                    "",
                ),
                new_stk_frame(
                    "ffffffffffffffffffffffffffffffff",
                    "Zqxj Wobble",
                    2,
                    "",
                ),
                new_stk_frame(
                    "11111111111111111111111111111111",
                    "Yuji Itadori Bundle",
                    2,
                    "",
                ),
                new_stk_frame(
                    "22222222222222222222222222222222",
                    "Mermaid Mirage Bundle",
                    2,
                    "",
                ),
            ],
        );
        assert_eq!(result.added.len(), 5);
        assert_eq!(merged.frames[0].name, "Dark Moon");
        assert_eq!(merged.frames[0].vi, "Trăng Tối");
        assert_eq!(merged.frames[1].vi, "Mũ phù thủy tím");
        assert_eq!(merged.frames[2].vi, "Zqxj Wobble");
        assert_eq!(merged.frames[3].name, "Yuji Itadori Bundle");
        assert_eq!(merged.frames[3].vi, "Gói Yuji Itadori");
        assert_eq!(merged.frames[4].name, "Mermaid Mirage Bundle");
        assert_eq!(merged.frames[4].vi, "Gói ảo ảnh nàng tiên cá");
    }

    #[test]
    fn stk_catalog_vi_dot2_khong_con_ten_anh_dai() {
        // Đợt 2 2026-12-03: catalog tĩnh 1–200 + Premium 201–220 phải
        // có `vi` tiếng Việt; chỉ tên riêng/thương hiệu mới giữ
        // nguyên tên Anh (whitelist dưới — `vi` == `name` có chủ ý).
        // Renumber theo mục 2026-12-03: whitelist theo id MỚI
        // (cùng 20 khung tên riêng/thương hiệu, chỉ id đổi).
        // Dedup đợt 2 2026-12-05: id ≥18 dồn xuống 2 bậc (18→16, …).
        const PROPER_NOUN_IDS: &[u32] = &[
            10, 17, 18, 21, 24,
            53, 58, 79, 90, 92,
            99, 100, 102, 104, 109,
            111, 113, 115, 120, 127,
        ];
        for d in STK_CATALOG.iter().chain(STK_PREMIUM_CATALOG.iter()) {
            assert!(!d.vi.trim().is_empty(), "khung #{} thiếu vi", d.id);
            if PROPER_NOUN_IDS.contains(&d.id) {
                assert_eq!(d.vi, d.name, "khung #{} tên riêng phải giữ vi == name", d.id);
            } else {
                assert_ne!(d.vi, d.name, "khung #{} ({}) chưa có vi tiếng Việt", d.id, d.name);
            }
        }
        // Spot-check bản dịch đợt 2.
        assert_eq!(stk_decoration(46).unwrap().vi, "Mũ mèo Neon");
        assert_eq!(stk_decoration(51).unwrap().vi, "Mèo tinh nghịch");
        assert_eq!(stk_decoration(64).unwrap().vi, "Hào quang tím");
        assert_eq!(stk_decoration(16).unwrap().vi, "Rơi nước mắt");
        assert_eq!(stk_decoration(44).unwrap().vi, "Mắt tiên tri");
        assert_eq!(stk_decoration(129).unwrap().vi, "Phượng hoàng");
        assert_eq!(stk_decoration(66).unwrap().vi, "Tôi đang nhảy!");
        assert_eq!(stk_decoration(116).unwrap().vi, "Zed hoa linh");
        assert_eq!(
            stk_decoration(131).unwrap().vi,
            "Đồng hồ người giữ thời gian"
        );
        // Dedup 2026-12-05: `name`/`vi`/`file` không đổi, chỉ id đổi
        // (200→170 đợt 1, 170→168 đợt 2; 162→133 đợt 1, 133→131 đợt 2);
        // khung trùng màu đã xoá (vd Neon Cat Hoodie (Blue) cũ #70);
        // file giữ tên cũ theo id cũ.
        assert_eq!(stk_decoration(46).unwrap().name, "Neon Cat Hoodie");
        assert_eq!(stk_decoration(131).unwrap().name, "Timekeeper's Clock");
        assert_eq!(
            stk_decoration(131).unwrap().file,
            "200_timekeepers_clock.png"
        );
    }

    #[test]
    fn backfill_stk_overlay_vi_dich_khung_cu_giu_khung_da_dich() {
        // Hồi quy lỗi 6: overlay hiện có (221–317) có `vi` == tên
        // Anh; khi load phải dịch lại bằng cùng từ điển lỗi 5, khung
        // đã có `vi` tiếng Việt giữ nguyên, `name`/`id` không đổi.
        // (Test ở tầng hàm thuần: load thật đọc global OnceLock nên
        // không gọi trực tiếp trong suite chung.)
        let mut frames = vec![
            StkOverlayFrame {
                id: 221,
                name: "Midnight Witch Hat".to_string(),
                vi: "Midnight Witch Hat".to_string(),
                file: "221_a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png".to_string(),
                icon: String::new(),
                url: "https://x/221".to_string(),
                category_id: 2,
            },
            StkOverlayFrame {
                id: 222,
                name: "Snow Wolf".to_string(),
                vi: String::new(),
                file: "222_a_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png".to_string(),
                icon: String::new(),
                url: "https://x/222".to_string(),
                category_id: 2,
            },
            StkOverlayFrame {
                id: 223,
                name: "Mũ phù thủy bóng đêm".to_string(),
                vi: "Mũ phù thủy bóng đêm".to_string(),
                file: "223_a_cccccccccccccccccccccccccccccccc.png".to_string(),
                icon: String::new(),
                url: "https://x/223".to_string(),
                category_id: 2,
            },
            StkOverlayFrame {
                id: 224,
                name: "Zqxj Wobble".to_string(),
                vi: "Zqxj Wobble".to_string(),
                file: "224_a_dddddddddddddddddddddddddddddddd.png".to_string(),
                icon: String::new(),
                url: "https://x/224".to_string(),
                category_id: 2,
            },
        ];
        assert!(backfill_stk_overlay_vi(&mut frames));
        assert_eq!(frames[0].vi, "Mũ phù thủy bóng đêm");
        assert_eq!(frames[0].id, 221);
        assert_eq!(frames[0].name, "Midnight Witch Hat");
        assert_eq!(frames[1].vi, "Sói tuyết");
        assert_eq!(frames[2].vi, "Mũ phù thủy bóng đêm");
        assert_eq!(frames[3].vi, "Zqxj Wobble");
        // Chạy lại: không còn gì để đổi (lũy đẳng).
        assert!(!backfill_stk_overlay_vi(&mut frames));
    }

    /// Hồi quy deadlock: `stk_overlay_add_new` giữ khóa GHI rồi merge —
    /// merge cũ đọc lại overlay global (khóa ĐỌC) → `RwLock` không tái
    /// nhập nên treo vĩnh viễn, /get dis không bao giờ xong.
    /// Test này THAY ĐỔI global overlay (tổng 188→189) nên KHÔNG chạy
    /// trong suite chung — chỉ chạy riêng:
    /// `cargo test -p commands --lib -- --ignored stk_overlay_add_new_ghi_file`
    /// (chạy dưới `timeout 60`: nếu deadlock quay lại thì test treo).
    #[test]
    #[ignore]
    fn stk_overlay_add_new_ghi_file_va_doc_lai_duoc() {
        let dir = std::env::temp_dir()
            .join(format!("jt-getdis-overlay-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("stk_catalog_extra.json");
        std::env::set_var("STK_OVERLAY_PATH", &path);
        let added = stk_overlay_add_new(vec![new_stk_frame(
            "a065206df7b011a5510e4e5bca7d49be",
            "Fire",
            0,
            "Elements",
        )])
        .expect("ghi overlay");
        assert_eq!(added.added.len(), 1);
        assert_eq!(added.added[0].id, 221);
        assert_eq!(stk_total_frames(), 189);
        assert_eq!(stk_decoration(221).map(|d| d.name), Some("Fire"));
        let raw = std::fs::read_to_string(&path).expect("file overlay");
        assert!(raw.contains("\"Fire\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stk_plan_menu_va_loi() {
        let step = stk_plan(&[], "/");
        assert!(matches!(step, AutoStep::SendStkCategoryTable));
        let step = stk_plan(&args(&["dis", "muc", "1"]), "/");
        assert!(matches!(
            step,
            AutoStep::SendStkCategoryDetail {
                category_id: 1,
                page: 1
            }
        ));
        let step = stk_plan(&args(&["dis", "12"]), "/");
        assert!(matches!(step, AutoStep::ProcessStk { decoration_id: 12 }));
        let step = stk_plan(&args(&["12"]), "/");
        match step {
            AutoStep::Reply(t) => {
                assert!(t.contains("Cú pháp:"), "got: {t}");
                assert!(t.contains("/stk dis"), "got: {t}");
            }
            _ => panic!("mong Reply lỗi cú pháp số trần, got {step:?}"),
        }
        let step = stk_plan(&args(&["999"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Cú pháp:"), "got: {t}"),
            _ => panic!("mong Reply lỗi, got {step:?}"),
        }
        // `/stk premium` → chi tiết mục Premium (mục 11).
        let step = stk_plan(&args(&["premium"]), "/");
        assert!(matches!(
            step,
            AutoStep::SendStkCategoryDetail {
                category_id: 11,
                page: 1
            }
        ));
        // Mục 11 đã tồn tại (Premium) nên lỗi mục phải dùng số khác.
        let step = stk_plan(&args(&["dis", "muc", "12"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Mục #12 không tồn tại")),
            _ => panic!("mong Reply lỗi mục, got {step:?}"),
        }
    }

    #[test]
    fn stk_random_top_doi_plan() {
        // `/stk random` trần → random cả catalog (luôn chạy, không bị
        // công tắc random màu ảnh hưởng).
        let step = stk_plan(&args(&["random"]), "/");
        assert!(
            matches!(step, AutoStep::ProcessStkRandom),
            "got: {step:?}"
        );
        // `/stk random mau` (không on/off) → thẻ trạng thái, KHÔNG chạy
        // random; gõ có dấu "màu" cũng nhận.
        for w in ["mau", "màu", "MÀU"] {
            let step = stk_plan(&args(&["random", w]), "/");
            assert!(
                matches!(step, AutoStep::SendStkRandomMauStatus),
                "got: {step:?}"
            );
        }
        // `/stk random mau on|off` → công tắc nhóm (router kiểm quyền
        // admin bot).
        let step = stk_plan(&args(&["random", "mau", "on"]), "/");
        assert!(
            matches!(step, AutoStep::SetStkRandomMauEnabled { enabled: true }),
            "got: {step:?}"
        );
        let step = stk_plan(&args(&["random", "mau", "off"]), "/");
        assert!(
            matches!(step, AutoStep::SetStkRandomMauEnabled { enabled: false }),
            "got: {step:?}"
        );
        // Random màu là RECOLOR, user KHÔNG nhập màu: gõ màu sau
        // `random` là sai cú pháp.
        let step = stk_plan(&args(&["random", "đỏ"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Cú pháp: /stk random")),
            _ => panic!("mong Reply lỗi cú pháp, got {step:?}"),
        }
        // `/stk top` → thẻ top tuần.
        let step = stk_plan(&args(&["top"]), "/");
        assert!(matches!(step, AutoStep::SendStkTop), "got: {step:?}");
        // `/stk đôi` → duo, không số = random khung; có số = khung đó.
        let step = stk_plan(&args(&["đôi"]), "/");
        assert!(
            matches!(step, AutoStep::ProcessStkDuo { decoration_id: None }),
            "got: {step:?}"
        );
        let step = stk_plan(&args(&["doi", "12"]), "/");
        assert!(
            matches!(step, AutoStep::ProcessStkDuo { decoration_id: Some(12) }),
            "got: {step:?}"
        );
        let step = stk_plan(&args(&["doi", "999"]), "/");
        match step {
            AutoStep::Reply(t) => assert!(t.contains("Khung #999 không tồn tại")),
            _ => panic!("mong Reply lỗi khung, got {step:?}"),
        }
        // Caption trạng thái random màu: BẬT và TẮT.
        assert!(stk_random_mau_status_caption_text("@A", true).contains("BẬT"));
        assert!(stk_random_mau_status_caption_text("@A", false).contains("TẮT"));
    }

    #[test]
    fn stk_tuan_va_top_dem() {
        // Bucket tuần đổi đúng 00:00 thứ 2 (UTC): thứ 2 2026-11-30
        // 00:00 và chủ nhật 2026-12-06 23:59 cùng bucket; thứ 2 sau +1.
        let mon = 1_795_996_800u64; // Mon 2026-11-30 00:00 UTC
        let sun = 1_796_601_540u64; // Sun 2026-12-06 23:59 UTC
        let mon2 = 1_796_601_600u64; // Mon 2026-12-07 00:00 UTC
        assert_eq!(stk_week_bucket(mon), stk_week_bucket(sun));
        assert_eq!(stk_week_bucket(mon2), stk_week_bucket(mon) + 1);
        // Đếm + reset sang tuần mới + sắp xếp (hòa thì id nhỏ trước).
        let mut counts = std::collections::HashMap::new();
        let mut week = 0u64;
        stk_top_record(&mut counts, &mut week, mon, 12);
        stk_top_record(&mut counts, &mut week, mon, 12);
        stk_top_record(&mut counts, &mut week, mon, 3);
        assert_eq!(stk_top_sorted(&counts, 10), vec![(12, 2), (3, 1)]);
        stk_top_record(&mut counts, &mut week, mon2, 5);
        assert_eq!(week, stk_week_bucket(mon2));
        assert_eq!(stk_top_sorted(&counts, 10), vec![(5, 1)]);
        // Caption top: rỗng và có số liệu.
        assert!(stk_top_caption_text("@A", 0, 0).contains("Chưa có lượt dùng"));
        assert!(stk_top_caption_text("@A", 14, 2).contains("Tổng 14 lượt"));
    }

    // ---------- autodown ----------
    #[test]
    fn autodown_plan_on_off_status() {
        let cfg = AutodownConfig::default();
        let stats = AutodownStats::default();
        let step = autodown_plan(&args(&["on"]), "/", true, false, &cfg, &stats);
        match step {
            AutoStep::SetThreadFlagThenReply { key, value, text } => {
                assert_eq!(key, "autodown");
                assert_eq!(value, json!({ "enabled": true }));
                assert!(text.contains("BẬT"));
            }
            _ => panic!("mong SetThreadFlagThenReply, got {step:?}"),
        }
        let step = autodown_plan(&args(&["status"]), "/", true, true, &cfg, &stats);
        match step {
            AutoStep::Reply(t) => {
                assert!(t.contains("Nhóm: BẬT"));
                assert!(t.contains("Rate: 5/300s"));
                assert!(t.contains("Max video: 200MB"));
                assert!(t.contains("Circuits: tiktok:ok"));
            }
            _ => panic!("mong Reply status, got {step:?}"),
        }
        let step = autodown_plan(&args(&["on"]), "/", false, false, &cfg, &stats);
        match step {
            AutoStep::Reply(t) => assert!(t.contains("chỉ dùng trong nhóm")),
            _ => panic!("mong Reply chỉ-nhóm, got {step:?}"),
        }
    }

    // ---------- autosend ----------
    #[test]
    fn autosend_hourly_messages_du_bang() {
        assert_eq!(HOURLY_MESSAGES.len(), 19);
        assert_eq!(hourly_message(6).unwrap(), hourly_message(6).unwrap());
        assert!(hourly_message(1).is_none()); // giờ im lặng
        assert!(hourly_message(5).is_none());
        assert!(hourly_message(0).is_some());
    }

    #[test]
    fn autosend_tick_message_dung_format() {
        // 2026-11-25 00:00 UTC = 07:00 VN → câu 7h.
        let msg = autosend_tick_message_at(1_795_564_800).expect("7h phải có tin");
        assert!(msg.contains("Bây Giờ Là: 07:00"));
        assert!(msg.contains("Buổi sáng đầy năng lượng"));
        // 2026-11-25 18:00 UTC = 01:00 VN → giờ im lặng.
        assert!(autosend_tick_message_at(1_795_629_600).is_none());
    }

    #[test]
    fn autosend_tick_due_gui_dung_gio_chua_gui() {
        // Bật, chưa gửi giờ 7h → gửi 1 tin câu 7h.
        let state = AutosendState {
            enabled: true,
            last_hour_key: Some("2026-11-25-06".to_string()),
        };
        let msg = autosend_tick_due(&state, 1_795_564_800).expect("7h, chưa gửi giờ này");
        assert!(msg.contains("Bây Giờ Là: 07:00"));
        assert!(msg.contains("Buổi sáng đầy năng lượng"));
    }

    #[test]
    fn autosend_tick_due_khong_gui_trung_gio() {
        // Bật nhưng đã gửi giờ 7h rồi → không gửi lại trong cùng giờ.
        let state = AutosendState {
            enabled: true,
            last_hour_key: Some("2026-11-25-07".to_string()),
        };
        assert!(autosend_tick_due(&state, 1_795_564_800).is_none());
    }

    #[test]
    fn autosend_tick_due_gui_lai_gio_moi() {
        // Đã gửi 7h, sang 8h → gửi lại 1 tin mới (câu 8h).
        let state = AutosendState {
            enabled: true,
            last_hour_key: Some("2026-11-25-07".to_string()),
        };
        let msg = autosend_tick_due(&state, 1_795_568_400).expect("8h phải gửi lại");
        assert!(msg.contains("Bây Giờ Là: 08:00"));
    }

    #[test]
    fn autosend_tick_due_tat_thi_khong_gui() {
        let state = AutosendState {
            enabled: false,
            last_hour_key: None,
        };
        assert!(autosend_tick_due(&state, 1_795_564_800).is_none());
    }

    #[test]
    fn autosend_tick_due_im_lang_1_den_5h_sang() {
        // Bật, chưa gửi — nhưng 01:00 và 03:00 giờ VN không có câu
        // theo giờ → im lặng.
        let state = AutosendState {
            enabled: true,
            last_hour_key: None,
        };
        assert!(autosend_tick_due(&state, 1_795_629_600).is_none()); // 01:00
        assert!(autosend_tick_due(&state, 1_795_636_800).is_none()); // 03:00
    }

    #[test]
    fn autosend_next_send_text_format() {
        // Chưa gửi giờ này → sắp gửi.
        assert_eq!(
            autosend_next_send_text(None, 1_795_564_800),
            "sắp gửi (trong vài phút tới)"
        );
        // Đã gửi giờ này (07h) → lần kế tiếp 08:00.
        assert_eq!(
            autosend_next_send_text(Some("2026-11-25-07"), 1_795_564_800),
            "đã gửi giờ 7 — lần kế tiếp: 08:00"
        );
    }

    #[test]
    fn autosend_plan_on_off_status_test() {
        let state = AutosendState::default();
        // Chưa bật + test → cảnh báo.
        let step = autosend_plan(&args(&["test"]), true, &state, &[], 1_795_564_800);
        match step {
            AutoStep::Reply(t) => assert!(t.contains("chưa bật autosend")),
            _ => panic!("mong Reply cảnh báo, got {step:?}"),
        }
        // Bật lần đầu → ghi cờ + gửi tin chào mừng ngay.
        let step = autosend_plan(&args(&["on"]), true, &state, &[], 1_795_564_800);
        match step {
            AutoStep::SetAutosendThenReply {
                enabled,
                hour_key,
                immediate,
                ..
            } => {
                assert!(enabled);
                assert_eq!(hour_key.as_deref(), Some("2026-11-25-07"));
                let imm = immediate.expect("bật lần đầu phải gửi tin ngay");
                assert!(imm.text.contains("Bây Giờ Là: 07:00"));
                assert!(imm.gif_url.is_none()); // không có gif → chỉ text
            }
            _ => panic!("mong SetAutosendThenReply, got {step:?}"),
        }
        // Không tham số → toggle (đang tắt → bật).
        let step = autosend_plan(&[], true, &state, &[], 1_795_564_800);
        assert!(matches!(
            step,
            AutoStep::SetAutosendThenReply { enabled: true, .. }
        ));
        // Status khi tắt.
        let step = autosend_plan(&args(&["status"]), true, &state, &[], 1_795_564_800);
        match step {
            AutoStep::Reply(t) => assert!(t.contains("ĐANG TẮT ❌")),
            _ => panic!("mong Reply status, got {step:?}"),
        }
        // Chat riêng → từ chối.
        let step = autosend_plan(&args(&["on"]), false, &state, &[], 1_795_564_800);
        match step {
            AutoStep::Reply(t) => assert!(t.contains("chỉ có thể dùng trong nhóm")),
            _ => panic!("mong Reply chỉ-nhóm, got {step:?}"),
        }
    }

    #[test]
    fn autosend_plan_test_gui_tin_that_va_gif() {
        // Đã bật + test lúc 07:00 → gửi tin thật theo giờ + GIF, KHÔNG
        // đổi trạng thái (cờ bật giữ nguyên, không đánh dấu giờ đã gửi).
        let state = AutosendState {
            enabled: true,
            last_hour_key: Some("2026-11-25-06".to_string()),
        };
        let gifs = vec![s("https://i.imgur.com/WgrgquD.gif")];
        let step = autosend_plan(&args(&["test"]), true, &state, &gifs, 1_795_564_800);
        match step {
            AutoStep::SetAutosendThenReply {
                enabled,
                hour_key,
                text,
                immediate,
            } => {
                assert!(enabled);
                assert_eq!(hour_key.as_deref(), Some("2026-11-25-06"));
                assert!(text.contains("Đã gửi tin thử"));
                let imm = immediate.expect("test phải gửi tin thật ngay");
                assert!(imm.text.contains("Bây Giờ Là: 07:00"));
                assert_eq!(
                    imm.gif_url.as_deref(),
                    Some("https://i.imgur.com/WgrgquD.gif")
                );
            }
            _ => panic!("mong SetAutosendThenReply, got {step:?}"),
        }
        // Alias "thu" cũng vậy.
        let step = autosend_plan(&args(&["thu"]), true, &state, &gifs, 1_795_564_800);
        assert!(matches!(
            step,
            AutoStep::SetAutosendThenReply { .. }
        ));
        // Giờ im lặng (03:00) → vẫn gửi tin fallback, không đánh dấu giờ.
        let step = autosend_plan(&args(&["test"]), true, &state, &gifs, 1_795_636_800);
        match step {
            AutoStep::SetAutosendThenReply {
                hour_key, immediate, ..
            } => {
                assert_eq!(hour_key.as_deref(), Some("2026-11-25-06"));
                let imm = immediate.expect("giờ im lặng vẫn gửi tin fallback");
                assert!(imm.text.contains("Đây Là Tin Nhắn Tự Động (1 tiếng/lần)"));
            }
            _ => panic!("mong SetAutosendThenReply, got {step:?}"),
        }
        // Không có gif → chỉ gửi text, vẫn là tin thật.
        let step = autosend_plan(&args(&["test"]), true, &state, &[], 1_795_564_800);
        match step {
            AutoStep::SetAutosendThenReply { immediate, .. } => {
                let imm = immediate.expect("không gif vẫn gửi text thật");
                assert!(imm.gif_url.is_none());
                assert!(imm.text.contains("Bây Giờ Là: 07:00"));
            }
            _ => panic!("mong SetAutosendThenReply, got {step:?}"),
        }
    }

    // ---------- overlay GIF autosend (/add gif) ----------
    fn addgif_tmp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("addgif-test-{}-{tag}", std::process::id()))
    }

    #[test]
    fn autosend_gif_overlay_luu_doc_gop_khu_trung() {
        let dir = addgif_tmp_dir("overlay");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("extra.json");
        // Chưa có file → rỗng.
        assert!(load_extra_autosend_gifs_from(&path).is_empty());
        // Lưu + đọc lại.
        let urls = vec![
            s("https://i.imgur.com/AAA.gif"),
            s("https://i.imgur.com/BBB.gif"),
        ];
        save_extra_autosend_gifs_to(&path, &urls).expect("ghi overlay");
        assert_eq!(load_extra_autosend_gifs_from(&path), urls);
        // Gộp: gốc trước, thêm sau, khử trùng.
        let base = vec![
            s("https://i.imgur.com/AAA.gif"),
            s("https://i.imgur.com/CCC.gif"),
        ];
        let merged = merge_autosend_gif_urls(&base, &load_extra_autosend_gifs_from(&path));
        assert_eq!(
            merged,
            vec![
                s("https://i.imgur.com/AAA.gif"),
                s("https://i.imgur.com/CCC.gif"),
                s("https://i.imgur.com/BBB.gif"),
            ]
        );
        // File hỏng → rỗng, không crash.
        std::fs::write(&path, "{khong-phai-json").unwrap();
        assert!(load_extra_autosend_gifs_from(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosend_gif_add_extra_trung_thi_khong_ghi_lai() {
        let dir = addgif_tmp_dir("add");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let base_path = dir.join("base.json");
        let extra_path = dir.join("extra.json");
        std::fs::write(
            &base_path,
            "[\"https://i.imgur.com/BASE.gif\"]",
        )
        .unwrap();
        // Thêm mới → (true, 2).
        let (added, total) =
            add_extra_autosend_gif_at("https://i.imgur.com/NEW.gif", &base_path, &extra_path)
                .expect("thêm mới");
        assert!(added);
        assert_eq!(total, 2);
        // Thêm lại URL vừa thêm → (false, 2), không ghi đè.
        let (added, total) =
            add_extra_autosend_gif_at("https://i.imgur.com/NEW.gif", &base_path, &extra_path)
                .expect("thêm trùng overlay");
        assert!(!added);
        assert_eq!(total, 2);
        // Thêm URL đã có trong gốc → (false, 2).
        let (added, total) =
            add_extra_autosend_gif_at("https://i.imgur.com/BASE.gif", &base_path, &extra_path)
                .expect("thêm trùng gốc");
        assert!(!added);
        assert_eq!(total, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Catalog 168 khung Discord — sinh từ core/data/stkDiscord200.json
/// (version trong JSON: 1). Thứ tự mảng = id 1..=168.
/// Dedup 2026-12-05: đã xoá 30 khung trùng màu đợt 1 + 2 khung đợt 2
/// (giữ 1 khung/nhóm, xem `STK_FRAME_ID_RENUMBER` /
/// `STK_FRAME_ID_RENUMBER_V2`); file giữ tên cũ theo id cũ.
pub static STK_CATALOG: &[StkDecoration; 168] = &[
    StkDecoration { id: 1, name: "Angry", vi: "Tức giận", file: "1_a_3c97a2d37f433a7913a1c7b7a735d000.png", icon: "💢" },
    StkDecoration { id: 2, name: "Cat Ears", vi: "Tai mèo", file: "2_a_c3cffc19e9784f7d0b005eecdf1b566e.png", icon: "🐱" },
    StkDecoration { id: 3, name: "Dismay", vi: "Hoang mang", file: "3_a_51d3bb502109eec26c76386ec980bc8b.png", icon: "💧" },
    StkDecoration { id: 4, name: "Dragon Balls", vi: "Ngọc rồng", file: "18_dragon_balls.png", icon: "🔮" },
    StkDecoration { id: 5, name: "Kitsune", vi: "Cáo Kitsune", file: "21_kitsune.png", icon: "🦊" },
    StkDecoration { id: 6, name: "Starry Eyed", vi: "Mắt sao lung linh", file: "46_starry_eyed.png", icon: "🤩" },
    StkDecoration { id: 7, name: "In Love Hearts", vi: "Mắt trái tim yêu thương", file: "47_in_love.png", icon: "😍" },
    StkDecoration { id: 8, name: "Shocked Pulse", vi: "Giật mình kinh ngạc", file: "48_shocked.png", icon: "⚡" },
    StkDecoration { id: 9, name: "Soul Leaving Body", vi: "Hồn lìa khỏi xác", file: "49_soul_leaving_body.png", icon: "👻" },
    StkDecoration { id: 10, name: "Rawr xD", vi: "Rawr xD", file: "58_rawr_xd.png", icon: "✨" },
    StkDecoration { id: 11, name: "Shy", vi: "Ngại ngùng", file: "66_shy.png", icon: "🥺" },
    StkDecoration { id: 12, name: "Shy (In Love)", vi: "Ngại ngùng (Đang yêu)", file: "67_shy_in_love.png", icon: "💖" },
    StkDecoration { id: 13, name: "Magical Girl", vi: "Cô gái ma thuật", file: "69_magical_girl.png", icon: "🧙" },
    StkDecoration { id: 14, name: "Sakura Scholar", vi: "Học giả hoa anh đào", file: "70_sakura_scholar.png", icon: "🌸" },
    StkDecoration { id: 15, name: "Sweat Drops", vi: "Giọt mồ hôi", file: "76_sweat_drops.png", icon: "💧" },
    StkDecoration { id: 16, name: "In Tears", vi: "Rơi nước mắt", file: "98_in_tears.png", icon: "😭" },
    StkDecoration { id: 17, name: "Gomah", vi: "Gomah", file: "169_gomah.png", icon: "✨" },
    StkDecoration { id: 18, name: "Shenron", vi: "Shenron", file: "170_shenron.png", icon: "🐉" },
    StkDecoration { id: 19, name: "Mini Goku", vi: "Goku nhỏ", file: "171_mini_goku.png", icon: "✨" },
    StkDecoration { id: 20, name: "Mini Vegeta", vi: "Vegeta nhỏ", file: "172_mini_vegeta.png", icon: "✨" },
    StkDecoration { id: 21, name: "Glorio", vi: "Glorio", file: "173_glorio.png", icon: "✨" },
    StkDecoration { id: 22, name: "Mini Supreme Kai", vi: "Thần Kai nhỏ", file: "174_mini_supreme_kai.png", icon: "✨" },
    StkDecoration { id: 23, name: "Mini Piccolo", vi: "Piccolo nhỏ", file: "175_mini_piccolo.png", icon: "✨" },
    StkDecoration { id: 24, name: "Panzy", vi: "Panzy", file: "176_panzy.png", icon: "✨" },
    StkDecoration { id: 25, name: "Solar Orbit", vi: "Vòng lửa Mặt Trời", file: "8_a_9a6bf0ab30a6719d6eb09fa4996984ca.png", icon: "🔥" },
    StkDecoration { id: 26, name: "Stardust", vi: "Bụi sao tinh tú", file: "9_a_a47890109a231f72dae7b17b27164676.png", icon: "✨" },
    StkDecoration { id: 27, name: "Glowing Runes", vi: "Cổ tự ma thuật", file: "16_glowing_runes.png", icon: "🌀" },
    StkDecoration { id: 28, name: "Fire Flame", vi: "Lửa rực cháy", file: "23_fire.png", icon: "🔥" },
    StkDecoration { id: 29, name: "Ocean Wave", vi: "Sóng biển", file: "24_water.png", icon: "🌊" },
    StkDecoration { id: 30, name: "Lightning Surge", vi: "Sấm sét", file: "25_lightning.png", icon: "⚡" },
    StkDecoration { id: 31, name: "Black Hole", vi: "Hố đen vũ trụ", file: "26_black_hole.png", icon: "🌌" },
    StkDecoration { id: 32, name: "Purple Magic Portal", vi: "Cổng ma thuật tím", file: "34_magic_portal_purple.png", icon: "🌀" },
    StkDecoration { id: 33, name: "Fairy Sprites", vi: "Tiên nữ lấp lánh", file: "35_fairy_sprites.png", icon: "✨" },
    StkDecoration { id: 34, name: "Phoenix Aura", vi: "Phượng hoàng lửa", file: "36_phoenix.png", icon: "🦅" },
    StkDecoration { id: 35, name: "Water Bubbles", vi: "Bong bóng nước", file: "38_bubble.png", icon: "🫧" },
    StkDecoration { id: 36, name: "Astral Aura", vi: "Hào quang thiên thể", file: "159_astral_aura.png", icon: "✨" },
    StkDecoration { id: 37, name: "Heartbloom", vi: "Trái tim nở hoa", file: "15_heartbloom.png", icon: "💖" },
    StkDecoration { id: 38, name: "Ghosts", vi: "Bóng ma bí ẩn", file: "17_ghosts.png", icon: "👻" },
    StkDecoration { id: 39, name: "Aim For Love", vi: "Mũi tên tình yêu", file: "40_aim_for_love.png", icon: "💘" },
    StkDecoration { id: 40, name: "Lovestruck", vi: "Si tình", file: "41_lovestruck.png", icon: "💕" },
    StkDecoration { id: 41, name: "Crimson Candlelight", vi: "Ánh nến đỏ thắm", file: "42_candlelight_crimson.png", icon: "🕯️" },
    StkDecoration { id: 42, name: "Bloodthirsty", vi: "Khát máu", file: "43_bloodthirsty.png", icon: "🩸" },
    StkDecoration { id: 43, name: "Midnight Witch Hat", vi: "Mũ phù thủy bóng đêm", file: "44_witch_hat_midnight.png", icon: "🧙‍♀️" },
    StkDecoration { id: 44, name: "Eye of Prophesy", vi: "Mắt tiên tri", file: "132_eye_of_prophesy.png", icon: "👁️" },
    StkDecoration { id: 45, name: "Astronaut Helmet", vi: "Mũ phi hành gia", file: "7_a_c9b84ee80a335a9d59b69352e34574f6.png", icon: "👨‍🚀" },
    StkDecoration { id: 46, name: "Neon Cat Hoodie", vi: "Mũ mèo Neon", file: "19_neon_cat_hoodie.png", icon: "🐾" },
    StkDecoration { id: 47, name: "Devil Horns", vi: "Sừng ác ma", file: "22_devil.png", icon: "😈" },
    StkDecoration { id: 48, name: "Ramen Bowl", vi: "Tô mì Ramen bốc khói", file: "45_ramen_bowl.png", icon: "🍜" },
    StkDecoration { id: 49, name: "Neon Decora Hair", vi: "Tóc Decora Neon", file: "54_neon_decora_hair.png", icon: "✨" },
    StkDecoration { id: 50, name: "Neon Spike Choker", vi: "Vòng cổ gai Neon", file: "55_neon_spike_choker.png", icon: "✨" },
    StkDecoration { id: 51, name: "Mischievous Kitties", vi: "Mèo tinh nghịch", file: "56_mischievous_kitties.png", icon: "🐱" },
    StkDecoration { id: 52, name: "Skully Charms", vi: "Bùa đầu lâu", file: "57_skully_charms.png", icon: "💀" },
    StkDecoration { id: 53, name: "O.N.I", vi: "O.N.I", file: "61_o_n_i.png", icon: "👺" },
    StkDecoration { id: 54, name: "Jingasa", vi: "Mũ Jingasa", file: "62_jingasa.png", icon: "✨" },
    StkDecoration { id: 55, name: "Cat Onesie", vi: "Đồ mèo liền thân", file: "63_cat_onesie.png", icon: "🐱" },
    StkDecoration { id: 56, name: "Sushi Roll", vi: "Cuộn Sushi", file: "71_sushi_roll.png", icon: "🍣" },
    StkDecoration { id: 57, name: "Ramen Bowl (Toppings)", vi: "Tô mì Ramen (Đầy topping)", file: "72_ramen_bowl_toppings.png", icon: "🍜" },
    StkDecoration { id: 58, name: "Bing Bong", vi: "Bing Bong", file: "138_bing_bong.png", icon: "✨" },
    StkDecoration { id: 59, name: "Moomoo Hood", vi: "Mũ trùm Moomoo", file: "148_moomoo_hood.png", icon: "🐮" },
    StkDecoration { id: 60, name: "Bandit Mask", vi: "Mặt nạ cướp", file: "153_bandit_mask.png", icon: "👺" },
    StkDecoration { id: 61, name: "Steampunk Cat Ears", vi: "Tai mèo Steampunk", file: "196_steampunk_cat_ears.png", icon: "🐱" },
    StkDecoration { id: 62, name: "Bowler Hat", vi: "Mũ quả dưa", file: "198_bowler_hat.png", icon: "✨" },
    StkDecoration { id: 63, name: "Ki Energy", vi: "Khí thế", file: "4_a_f3af281c65cf0cf590e9e1f59e9c6cf6.png", icon: "⚡" },
    StkDecoration { id: 64, name: "Radiating Energy", vi: "Hào quang tím", file: "5_a_c7e1751e8122f1b475cb3006966fb28c.png", icon: "🔮" },
    StkDecoration { id: 65, name: "Rumbling", vi: "Rung chuyển", file: "68_rumbling.png", icon: "💥" },
    StkDecoration { id: 66, name: "I'm Dancin'!", vi: "Tôi đang nhảy!", file: "151_im_dancin.png", icon: "✨" },
    StkDecoration { id: 67, name: "Finger Gun", vi: "Súng ngón tay", file: "152_finger_gun.png", icon: "✨" },
    StkDecoration { id: 68, name: "Loot Lightshow", vi: "Ánh sáng chiến lợi phẩm", file: "156_loot_lightshow.png", icon: "✨" },
    StkDecoration { id: 69, name: "Brass Beats", vi: "Nhịp đồng thau", file: "199_brass_beats.png", icon: "🎧" },
    StkDecoration { id: 70, name: "Trick Pumpkin", vi: "Bí ngô lừa", file: "101_trick_pumpkin.png", icon: "🎃" },
    StkDecoration { id: 71, name: "Treat Pumpkin", vi: "Bí ngô kẹo", file: "102_treat_pumpkin.png", icon: "🎃" },
    StkDecoration { id: 72, name: "Trick Spider", vi: "Nhện lừa", file: "103_trick_spider.png", icon: "🕷️" },
    StkDecoration { id: 73, name: "Treat Spider", vi: "Nhện kẹo", file: "104_treat_spider.png", icon: "🕷️" },
    StkDecoration { id: 74, name: "Trick Skull", vi: "Đầu lâu lừa", file: "105_trick_skull.png", icon: "💀" },
    StkDecoration { id: 75, name: "Treat Skull", vi: "Đầu lâu kẹo", file: "106_treat_skull.png", icon: "💀" },
    StkDecoration { id: 76, name: "Treat Ghost", vi: "Ma kẹo", file: "107_treat_ghost.png", icon: "👻" },
    StkDecoration { id: 77, name: "The Final Peel", vi: "Vỏ chuối cuối cùng", file: "108_the_final_peel.png", icon: "🍌" },
    StkDecoration { id: 78, name: "Airona Fireworks", vi: "Pháo hoa Airona", file: "114_airona_fireworks.png", icon: "🎆" },
    StkDecoration { id: 79, name: "Wendy’s x Wednesday", vi: "Wendy’s x Wednesday", file: "136_wendys_x_wednesday.png", icon: "✨" },
    StkDecoration { id: 80, name: "Reyna's Leer", vi: "Mắt Reyna", file: "6_a_a87e3efa4de2956331831681231ce63b.png", icon: "👁️" },
    StkDecoration { id: 81, name: "Hologram Dragon", vi: "Rồng Hologram", file: "12_hologram_dragon.png", icon: "🐉" },
    StkDecoration { id: 82, name: "UFO Abduction", vi: "Tàu ngoài hành tinh", file: "27_ufo.png", icon: "🛸" },
    StkDecoration { id: 83, name: "Glitch Matrix", vi: "Ma trận Glitch", file: "28_glitch.png", icon: "💠" },
    StkDecoration { id: 84, name: "Cybernetic Visor", vi: "Kính Cybernetic", file: "29_cybernetic.png", icon: "🕶️" },
    StkDecoration { id: 85, name: "Blade Storm", vi: "Bão phi tiêu Jett", file: "30_blade_storm.png", icon: "🗡️" },
    StkDecoration { id: 86, name: "Omen's Cowl", vi: "Mũ trùm Omen", file: "31_omens_cowl.png", icon: "👤" },
    StkDecoration { id: 87, name: "Viper Poison Cloud", vi: "Mây độc Viper", file: "32_viper_poison_cloud.png", icon: "🧪" },
    StkDecoration { id: 88, name: "Warframe Clem", vi: "Clem Warframe", file: "109_warframe_clem.png", icon: "✨" },
    StkDecoration { id: 89, name: "Dart Monkey", vi: "Khỉ phi tiêu", file: "110_dart_monkey.png", icon: "🐵" },
    StkDecoration { id: 90, name: "KOM", vi: "KOM", file: "111_kom.png", icon: "✨" },
    StkDecoration { id: 91, name: "Mr. M", vi: "Ông M", file: "112_mr_m.png", icon: "✨" },
    StkDecoration { id: 92, name: "skate.", vi: "skate.", file: "113_skate.png", icon: "🛹" },
    StkDecoration { id: 93, name: "Champions Tactibear", vi: "Gấu chiến Champions", file: "116_champions_tactibear.png", icon: "🧸" },
    StkDecoration { id: 94, name: "Cab Monster", vi: "Quái taxi", file: "121_cab_monster.png", icon: "👾" },
    StkDecoration { id: 95, name: "Black Phone 2", vi: "Điện thoại đen 2", file: "122_black_phone_2.png", icon: "📱" },
    StkDecoration { id: 96, name: "Atsu's Mask", vi: "Mặt nạ Atsu", file: "124_atsus_mask.png", icon: "👺" },
    StkDecoration { id: 97, name: "Tactibear Flex", vi: "Gấu Tacti khoe cơ", file: "126_tactibear_flex.png", icon: "🧸" },
    StkDecoration { id: 98, name: "Angela Avatar", vi: "Avatar Angela", file: "129_angela_avatar.png", icon: "✨" },
    StkDecoration { id: 99, name: "Echo 4", vi: "Echo 4", file: "130_echo_4.png", icon: "✨" },
    StkDecoration { id: 100, name: "NBA 2K26", vi: "NBA 2K26", file: "131_nba_2k26.png", icon: "✨" },
    StkDecoration { id: 101, name: "inZOI Psycat", vi: "Psycat inZOI", file: "133_inzoi_psycat.png", icon: "🐱" },
    StkDecoration { id: 102, name: "ESPN", vi: "ESPN", file: "134_espn.png", icon: "✨" },
    StkDecoration { id: 103, name: "BF Soldier Helmet", vi: "Mũ lính BF", file: "137_bf_soldier_helmet.png", icon: "🪖" },
    StkDecoration { id: 104, name: "Hank Hill", vi: "Hank Hill", file: "139_hank_hill.png", icon: "✨" },
    StkDecoration { id: 105, name: "The Entity", vi: "Thực thể", file: "140_the_entity.png", icon: "👾" },
    StkDecoration { id: 106, name: "Descendant", vi: "Hậu duệ", file: "141_descendant.png", icon: "✨" },
    StkDecoration { id: 107, name: "Sweet Tooth", vi: "Răng ngọt", file: "142_sweet_tooth.png", icon: "🍬" },
    StkDecoration { id: 108, name: "Chomp Chomp", vi: "Ngoạm ngoạm", file: "143_chomp_chomp.png", icon: "✨" },
    StkDecoration { id: 109, name: "Call of Duty: Mobile", vi: "Call of Duty: Mobile", file: "144_call_of_duty_mobile.png", icon: "✨" },
    StkDecoration { id: 110, name: "THPS Half Pipe", vi: "Ống trượt THPS", file: "146_thps_half_pipe.png", icon: "✨" },
    StkDecoration { id: 111, name: "Mecha BREAK", vi: "Mecha BREAK", file: "147_mecha_break.png", icon: "✨" },
    StkDecoration { id: 112, name: "VALORANT Summer Kickoff", vi: "VALORANT khởi động mùa hè", file: "149_valorant_summer_kickoff.png", icon: "✨" },
    StkDecoration { id: 113, name: "Palia", vi: "Palia", file: "150_palia.png", icon: "✨" },
    StkDecoration { id: 114, name: "Mad Moxxi", vi: "Moxxi điên", file: "154_mad_moxxi.png", icon: "✨" },
    StkDecoration { id: 115, name: "Elpis", vi: "Elpis", file: "155_elpis.png", icon: "✨" },
    StkDecoration { id: 116, name: "Spirit Blossom Zed", vi: "Zed hoa linh", file: "177_spirit_blossom_zed.png", icon: "✨" },
    StkDecoration { id: 117, name: "Spirit Blossom Morgana", vi: "Morgana hoa linh", file: "178_spirit_blossom_morgana.png", icon: "✨" },
    StkDecoration { id: 118, name: "Spirit Blossom Karma", vi: "Karma hoa linh", file: "179_spirit_blossom_karma.png", icon: "✨" },
    StkDecoration { id: 119, name: "Spirit Blossom Springs", vi: "Suối hoa linh", file: "180_spirit_blossom_springs.png", icon: "✨" },
    StkDecoration { id: 120, name: "Yunara", vi: "Yunara", file: "181_yunara.png", icon: "✨" },
    StkDecoration { id: 121, name: "Mech Flora", vi: "Cây máy móc", file: "197_mech_flora.png", icon: "🤖" },
    StkDecoration { id: 122, name: "Fallen Angel", vi: "Cánh thiên thần đen", file: "10_a_0559ecfc5e0d72ed1a2c5f1a6fd84558.png", icon: "🪽" },
    StkDecoration { id: 123, name: "Cyber Katana", vi: "Kiếm Cyber", file: "13_cyber_katana.png", icon: "🗡️" },
    StkDecoration { id: 124, name: "Malefic Crown", vi: "Vương miện hắc ám", file: "14_malefic_crown.png", icon: "👑" },
    StkDecoration { id: 125, name: "Angel Wings", vi: "Cánh thiên thần", file: "20_angel.png", icon: "👼" },
    StkDecoration { id: 126, name: "Flaming Sword", vi: "Kiếm lửa hừng hực", file: "33_flaming_sword.png", icon: "⚔️" },
    StkDecoration { id: 127, name: "Daredevil", vi: "Daredevil", file: "115_daredevil.png", icon: "✨" },
    StkDecoration { id: 128, name: "Travel Ring", vi: "Nhẫn du lịch", file: "117_travel_ring.png", icon: "💍" },
    StkDecoration { id: 129, name: "Phoenix", vi: "Phượng hoàng", file: "145_jean_grey_phoenix.png", icon: "🦅" },
    StkDecoration { id: 130, name: "Starlight Tiara", vi: "Vương miện ánh sao", file: "158_starlight_tiara.png", icon: "✨" },
    StkDecoration { id: 131, name: "Timekeeper's Clock", vi: "Đồng hồ người giữ thời gian", file: "200_timekeepers_clock.png", icon: "✨" },
    StkDecoration { id: 132, name: "Sakura", vi: "Hoa anh đào", file: "11_sakura.png", icon: "🌸" },
    StkDecoration { id: 133, name: "Aurora Borealis", vi: "Cực quang phương bắc", file: "37_aurora.png", icon: "🌌" },
    StkDecoration { id: 134, name: "Summer Fireflies", vi: "Đom đóm mùa hè", file: "39_fireflies.png", icon: "✨" },
    StkDecoration { id: 135, name: "Bonsai", vi: "Cây Bonsai", file: "59_bonsai.png", icon: "🪴" },
    StkDecoration { id: 136, name: "Sakura City", vi: "Thành phố hoa anh đào", file: "60_sakura_city.png", icon: "🌸" },
    StkDecoration { id: 137, name: "A Real Fungi", vi: "Nấm thật", file: "118_a_real_fungi.png", icon: "🍄" },
    StkDecoration { id: 138, name: "Dream Dive Stars", vi: "Sao lặn giấc mơ", file: "119_dream_dive_stars.png", icon: "✨" },
    StkDecoration { id: 139, name: "Lover Girl Autumn", vi: "Cô gái yêu mùa thu", file: "120_lover_girl_autumn.png", icon: "🍂" },
    StkDecoration { id: 140, name: "Autumn Foliage", vi: "Lá mùa thu", file: "125_autumn_foliage.png", icon: "🍂" },
    StkDecoration { id: 141, name: "Forest Frolic", vi: "Vui đùa trong rừng", file: "128_forest_frolic.png", icon: "🌲" },
    StkDecoration { id: 142, name: "Lunar Flowers", vi: "Hoa mặt trăng", file: "157_lunar_flowers.png", icon: "🌸" },
    StkDecoration { id: 143, name: "Luna Moths", vi: "Bướm đêm Luna", file: "160_luna_moths.png", icon: "✨" },
    StkDecoration { id: 144, name: "Moonlit Charms", vi: "Bùa ánh trăng", file: "161_moonlit_charms.png", icon: "🌙" },
    StkDecoration { id: 145, name: "Liquid Moon", vi: "Mặt trăng lỏng", file: "162_liquid_moon.png", icon: "🌙" },
    StkDecoration { id: 146, name: "Terrarium", vi: "Bể cây cảnh", file: "163_terrarium.png", icon: "✨" },
    StkDecoration { id: 147, name: "Mushcaps", vi: "Mũ nấm", file: "164_mushcaps.png", icon: "✨" },
    StkDecoration { id: 148, name: "Blossomburst", vi: "Hoa nở rộ", file: "165_blossomburst.png", icon: "✨" },
    StkDecoration { id: 149, name: "Rainy Canopy", vi: "Tán cây mưa", file: "167_rainy_canopy.png", icon: "✨" },
    StkDecoration { id: 150, name: "Snowdrops", vi: "Hoa tuyết", file: "168_snowdrops.png", icon: "❄️" },
    StkDecoration { id: 151, name: "Sunflowers", vi: "Hoa hướng dương", file: "183_sunflowers.png", icon: "🌸" },
    StkDecoration { id: 152, name: "Derpy Frog", vi: "Chú ếch ngố", file: "50_frog_derpy.png", icon: "🐸" },
    StkDecoration { id: 153, name: "Cosy Deer", vi: "Hươu ấm áp", file: "123_cosy_deer.png", icon: "🦌" },
    StkDecoration { id: 154, name: "Hoppy Boi", vi: "Cậu nhảy nhót", file: "127_hoppy_boi.png", icon: "✨" },
    StkDecoration { id: 155, name: "Cow Glider", vi: "Bò lượn", file: "135_cow_glider.png", icon: "🐮" },
    StkDecoration { id: 156, name: "Greenhouse Cat", vi: "Mèo nhà kính", file: "166_greenhouse_cat.png", icon: "🐱" },
    StkDecoration { id: 157, name: "Sippy Juice", vi: "Nước ép ống hút", file: "182_sippy_juice.png", icon: "❄️" },
    StkDecoration { id: 158, name: "Beach Hat", vi: "Mũ đi biển", file: "184_beach_hat.png", icon: "✨" },
    StkDecoration { id: 159, name: "a duck", vi: "Một chú vịt", file: "185_a_duck.png", icon: "🦆" },
    StkDecoration { id: 160, name: "Berry Bunny", vi: "Thỏ dâu", file: "186_berry_bunny.png", icon: "🐰" },
    StkDecoration { id: 161, name: "Mochi Bunny (Pink)", vi: "Thỏ Mochi (Hồng)", file: "187_mochi_bunny_pink.png", icon: "🐰" },
    StkDecoration { id: 162, name: "Nibbles", vi: "Gặm nhấm", file: "189_nibbles.png", icon: "✨" },
    StkDecoration { id: 163, name: "Donut Cow", vi: "Bò Donut", file: "190_donut_cow.png", icon: "🥐" },
    StkDecoration { id: 164, name: "Donut Cat", vi: "Mèo Donut", file: "191_donut_cat.png", icon: "🐱" },
    StkDecoration { id: 165, name: "Donut Bear", vi: "Gấu Donut", file: "192_donut_bear.png", icon: "🐻" },
    StkDecoration { id: 166, name: "Bread Doggy", vi: "Chó bánh mì", file: "193_bread_doggy.png", icon: "🐶" },
    StkDecoration { id: 167, name: "Ice Cream Frog", vi: "Ếch kem", file: "194_ice_cream_frog.png", icon: "❄️" },
    StkDecoration { id: 168, name: "Jelly Bear", vi: "Gấu thạch", file: "195_jelly_bear.png", icon: "🐻" },
];

/// Catalog khung Premium tĩnh (20 khung Discord Shop — trả phí trên
/// Discord, bot ghép MIỄN PHÍ cho mọi người dùng).
///
/// Nguồn: https://elwey.fr/decorations/ (trang liệt kê 708 khung
/// Discord Shop, đọc ngày 2026-12-01) — hash + tên + collection lấy
/// nguyên từ trang đó; ảnh tải từ CDN gốc của Discord
/// (`cdn.discordapp.com/avatar-decoration-presets/a_<hash>.png`,
/// xem `stk_frame_url`), byte giống hệt ảnh elwey. KHÔNG khung nào
/// trùng catalog 168 khung (đã kiểm tra hash + tên chuẩn hoá) và
/// không trùng dữ liệu test của /get dis ("Jack Skellington (Base)"
/// cố tình KHÔNG lấy để test overlay còn dùng được). Muốn thêm khung
/// Premium mới thì phải dời `STK_PREMIUM_LAST_ID` và mốc id overlay
/// theo (không nối tiếp id 221+ vì đó là vùng của overlay).
pub static STK_PREMIUM_CATALOG: &[StkDecoration; 20] = &[
    StkDecoration { id: 201, name: "Starlight Bundle", vi: "Gói Ánh Sao", file: "201_a_07a06a98a40f22c7f717fbb063eec0e3.png", icon: "✨" },
    StkDecoration { id: 202, name: "Ooogie Boogie (Base)", vi: "Oogie Boogie", file: "202_a_f8677689e87f66cdad68b9696fbd3ece.png", icon: "👻" },
    StkDecoration { id: 203, name: "Jack Skellington (Bones)", vi: "Jack Xương Khô", file: "203_a_bd4f2ec24aef14f147779f1490340ffc.png", icon: "💀" },
    StkDecoration { id: 204, name: "Sally's Potion", vi: "Thuốc của Sally", file: "204_a_7e81fa0417592ce61ca12ec98d085da4.png", icon: "🧪" },
    StkDecoration { id: 205, name: "Zero", vi: "Chú chó ma Zero", file: "205_a_7a21b35a01e3474c922f4055d8a32727.png", icon: "🐶" },
    StkDecoration { id: 206, name: "Ooogie Boogie (Bats)", vi: "Oogie Dơi Đêm", file: "206_a_716898b73bcc334d0df92eafe1b84f40.png", icon: "🦇" },
    StkDecoration { id: 207, name: "Bloodweb Bundle", vi: "Mạng Nhện Máu", file: "207_a_bb1e17c1e14d8bd73cbe06d948bbf9bd.png", icon: "🕸️" },
    StkDecoration { id: 208, name: "Dark Moon (Base)", vi: "Trăng Tối", file: "208_a_ad38a7dd006e5700ba9595e5e463a2a9.png", icon: "🌙" },
    StkDecoration { id: 209, name: "Dark Moon (Blood Moon)", vi: "Trăng Máu", file: "209_a_6cc06011b9ef1ffe3b39517ae00a0100.png", icon: "🩸" },
    StkDecoration { id: 210, name: "Void Pumpkins", vi: "Bí Ngô Hư Không", file: "210_a_8680dc0edb6204316cc50141ba60fb7b.png", icon: "🎃" },
    StkDecoration { id: 211, name: "Witching Hour Bundle", vi: "Giờ Phù Thủy", file: "211_a_2e3ef537ad942007c7582f18cd17220b.png", icon: "🧙" },
    StkDecoration { id: 212, name: "Hex's Hat", vi: "Mũ Phù Thủy Hex", file: "212_a_ea9e485919a47373eb2f05cc4a1d0c0c.png", icon: "🎩" },
    StkDecoration { id: 213, name: "Witch Dust", vi: "Bụi Phù Thủy", file: "213_a_39d94e0acd47c12e98b4f0bccf5694f4.png", icon: "✨" },
    StkDecoration { id: 214, name: "Grinning Gourds", vi: "Bầu Bí Cười", file: "214_a_f2cea6597b77a277ff458099d051ba62.png", icon: "🎃" },
    StkDecoration { id: 215, name: "Alt Raccoon", vi: "Gấu Trúc Mỹ", file: "215_a_628b1b338d3216a2a971083b2b2efffc.png", icon: "🦝" },
    StkDecoration { id: 216, name: "Snow Leopard", vi: "Báo Tuyết", file: "216_a_48ea85305bdf65404273af1efa467dc3.png", icon: "🐆" },
    StkDecoration { id: 217, name: "Ribbon Kitten", vi: "Mèo Ruy Băng", file: "217_a_940cc58c4d1a1789c7d0ee55ce581278.png", icon: "🐱" },
    StkDecoration { id: 218, name: "Bunny Babe", vi: "Thỏ Bunny", file: "218_a_2440982ce3fe9978fcf29cdac7cb4018.png", icon: "🐰" },
    StkDecoration { id: 219, name: "Lunar Wolf", vi: "Sói Mặt Trăng", file: "219_a_389fc7b1f648159a29b4d3fa7cade94c.png", icon: "🐺" },
    StkDecoration { id: 220, name: "Grogu Bundle", vi: "Grogu", file: "220_a_fff53c484a7da03e67af8ea73b777654.png", icon: "👽" },
];
