//! Pipeline thực thi Anti (`handleAntiEvent`) — port từ
//! `plugins/commands/anti.js` (hàm `handleAntiEvent`, 622 dòng) và
//! `core/runtime/intentionalRecall.js`.
//!
//! Toggle ghi cờ đã xong ở [`crate::toggle`] / [`crate::features`]; file này
//! là phase thực thi: khi có tin nhắn/sự kiện mới trong nhóm, kiểm tra 21 cờ
//! [`AntiFlags`] rồi trả về các bước [`AntiAction`] để router/listen thi
//! hành (xóa/kick/cảnh báo/khôi phục), theo đúng mẫu `AdminStep`/`AutoStep`.
//!
//! ## Thiết kế: logic thuần, đồng bộ, không gọi API
//! - Không gọi Zalo API, không đọc store, không gọi HTTP/OpenAI trực tiếp.
//! - Mọi việc cần I/O bất đồng bộ đều trả về một bước `Need*` — router làm
//!   xong thì gọi lại hàm `apply_*` tương ứng để đi tiếp:
//!   - `NeedUrlScan` → router quét URL bằng Zalo `scanURL` (có cache trong
//!     [`AntiRates`]) rồi gọi [`apply_url_scan`].
//!   - `NeedAiCheck` → router gọi OpenAI Moderations rồi gọi
//!     [`apply_ai_verdict`]. AI lỗi → gọi `apply_ai_verdict` với
//!     `explicit=false` để đi tiếp như JS (catch rồi rơi xuống kiểm tra URL).
//!   - `NeedQrDecode` → router tải ảnh + giải mã QR rồi gọi
//!     [`apply_qr_verdict`].
//! - Kiểm tra quyền QTV của bot (`getBotGroupRole`) do router làm TRƯỚC khi
//!   gọi hàm này và truyền vào qua `bot_role` (xem [`AntiInput`]). JS verify
//!   lazy sau khi phát hiện vi phạm; ở đây router tự cache role theo nhóm
//!   (vd 5 phút) nên chi phí tương đương. Chỉ resolve role khi
//!   [`AntiFlags::any_relevant`] là `true` — đó chính là fast path của
//!   `handleEvent` trong JS (nhóm không bật cờ nào thì không vào pipeline).
//! - Tin gốc để khôi phục (anti-undo) do router/listen tra từ map tin nhắn
//!   trong bộ nhớ theo `cliMsgId` rồi truyền vào `cached_undo`. Lưu ý:
//!   binary `message-cache` (stdin/stdout JSON) chỉ có op `upsert`/`delete`/
//!   `flush`/`stats`, KHÔNG có op đọc — nó chỉ là sidecar bền, map
//!   `cliMsgId → Value` phải sống trong tiến trình listen.
//!
//! ## Thứ tự kiểm tra (y hệt JS `handleAntiEvent`)
//! 1. Thu hồi chủ động / tin do Anti tự gửi → bỏ qua (tránh vòng lặp).
//! 2. Không phải nhóm / thiếu `threadId` / thiếu `uidFrom` → bỏ qua.
//! 3. Tin do bot gửi: bỏ qua trừ khi `allow_self_anti` là `true` (mặc định
//!    JS `config.allow_self_anti` là `false`).
//! 4. Không có cờ nào liên quan đang bật → bỏ qua.
//! 5. `group_event` (join) → `reaction` → `undo` → `message`:
//!    media (card/doodle/file/gif/location/video/voice/sticker) → QR/photo
//!    → payload lỗi → mention ẩn → từ cấm → AI nude → link nguy hiểm →
//!    link thường → spam sticker → spam tin nhắn.
//!
//! ## State
//! - [`AntiState`]: bộ đếm cảnh cáo + lịch sử join — BỀN, router load/save
//!   cùng ThreadData. `ThreadData` hiện CHƯA có các field này; cần bổ sung
//!   (hoặc lưu riêng 1 key store, vd `anti_state:<thread_id>`):
//!   `warnings: { "<key>_warnings": { uid: count } }`,
//!   `join_history: { uid: [ms, ...] }`, `join_warnings: { uid: count }`.
//!   `AntiOutcome` báo `state_changed` để router biết có cần lưu không.
//! - [`AntiRates`]: cửa sổ tốc độ (spam/reaction/sticker), cache quét URL,
//!   chống gọi AI trùng — CHỈ trong bộ nhớ, router giữ 1 cái duy nhất.
//! - [`AntiSelfEcho`]: chống kiểm duyệt lại chính tin Anti vừa gửi (TTL 5
//!   phút). Router gọi [`AntiSelfEcho::remember`] mỗi khi thực thi một
//!   action gửi tin (payload đã gửi + response nếu có), và
//!   [`AntiSelfEcho::forget`] nếu gửi lỗi (y hệt `sendAntiAction` của JS).
//! - [`IntentionalRecall`]: các lần thu hồi chủ động do lệnh khác thực hiện
//!   (game/card) — router đăng ký khi recall hộ lệnh khác, Anti-Recall sẽ
//!   bỏ qua các id đó (TTL 10 phút).
//!
//! ## Lệch nhỏ so với JS (ghi rõ, không giấu)
//! - `ThreadData` chưa có map cảnh cáo: router phải tự persist [`AntiState`]
//!   (xem trên). Nếu router chưa lưu, cảnh cáo mất khi restart.
//! - Xóa tin thiếu `cliMsgId`/`msgId`/`uidFrom`: JS throw → không gửi
//!   notice; Rust vẫn trả action xóa, router báo lỗi qua [`DeleteReport`]
//!   và notice sẽ kèm dòng lỗi (xem [`render_violation_notice`]).
//! - Timestamp khôi phục: format tay `DD/MM/YYYY, HH:MM:SS` (UTC+7), khớp
//!   `toLocaleString("vi-VN", { timeZone: "Asia/Ho_Chi_Minh" })` của JS.
//! - Chuẩn hóa từ cấm: NFC + lowercase + `đ`→`d` (dùng crate
//!   `unicode-normalization`); vị trí mention tính theo đơn vị UTF-16 như JS.
//! - URL scan: kiểm tra URL bằng tay (không dùng crate `url`); quét an toàn
//!   qua Zalo `scanURL` do router làm.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use unicode_normalization::UnicodeNormalization;

use crate::recall_log::RecalledMessage;
use crate::toggle::BotRole;

// ---------------------------------------------------------------------------
// Hằng số — y hệt JS
// ---------------------------------------------------------------------------

/// Số lần cảnh cáo tối đa trước khi kick (3 lần cảnh cáo, lần 4 kick).
pub const ANTI_NUDE_WARNING_LIMIT: u8 = 3;
/// Cửa sổ tính tái tham gia nhóm (10 phút).
pub const ANTI_JOIN_WINDOW_MS: u64 = 10 * 60 * 1000;
/// Cửa sổ spam reaction (10 giây).
pub const ANTI_REACTION_WINDOW_MS: u64 = 10_000;
/// Ngưỡng spam reaction: hơn 5 reaction / 10 giây.
pub const ANTI_REACTION_LIMIT: usize = 5;
/// Cửa sổ spam sticker (4 giây).
pub const ANTI_STICKER_SPAM_WINDOW_MS: u64 = 4_000;
/// Ngưỡng spam sticker: hơn 5 sticker / 4 giây.
pub const ANTI_STICKER_SPAM_LIMIT: usize = 5;
/// Cửa sổ spam tin nhắn (5 giây).
pub const ANTI_SPAM_WINDOW_MS: u64 = 5_000;
/// Ngưỡng spam tin nhắn: hơn 5 tin chữ / 5 giây.
pub const ANTI_SPAM_LIMIT: usize = 5;
/// TTL ghi nhớ tin Anti tự gửi (5 phút).
pub const ANTI_SELF_ECHO_TTL_MS: u64 = 5 * 60_000;
/// Giới hạn số echo key trong bộ nhớ.
pub const ANTI_SELF_ECHO_LIMIT: usize = 3000;
/// TTL ghi nhớ thu hồi chủ động (10 phút).
pub const INTENTIONAL_RECALL_TTL_MS: u64 = 10 * 60 * 1000;
/// Giới hạn số marker thu hồi chủ động.
pub const INTENTIONAL_RECALL_MAX: usize = 10_000;
/// Ngưỡng mặc định điểm sexual của OpenAI Moderations (0.9).
pub const ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT: f64 = 0.9;
/// Cache quét URL: tối đa 1000 URL.
pub const URL_SCAN_CACHE_MAX: usize = 1000;
/// TTL cache URL an toàn (30 giây) / không an toàn (120 giây).
pub const URL_SCAN_SAFE_TTL_MS: u64 = 30_000;
pub const URL_SCAN_UNSAFE_TTL_MS: u64 = 120_000;
/// Giới hạn số uid trong một map cảnh cáo (JS cắt bớt uid cũ nhất).
pub const WARNING_MAP_MAX: usize = 1000;
/// Ảnh QR: tối đa 5 MB (JS `ANTI_QR_MAX_IMAGE_BYTES`).
pub const ANTI_QR_MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

/// Thứ tự key trong `ANTI_PROTECTION_KEYS` của
/// `src/domain/moderation/protectionState.js`.
pub const ANTI_PROTECTION_KEYS: [&str; 21] = [
    "anti_nude",
    "anti_undo",
    "anti_danger_link",
    "anti_sticker_spam",
    "anti_link",
    "anti_spam",
    "anti_card",
    "anti_doodle",
    "anti_file",
    "anti_gif",
    "anti_join",
    "anti_location",
    "anti_other",
    "anti_photo",
    "anti_qr",
    "anti_reaction",
    "anti_sticker",
    "anti_taghide",
    "anti_video",
    "anti_voice",
    "anti_word",
];

// ---------------------------------------------------------------------------
// Cờ Anti của nhóm (21 cờ, map 1-1 từ ThreadData)
// ---------------------------------------------------------------------------

/// 21 cờ Anti của một nhóm. Router map từ `ThreadData` (cùng tên field,
/// `None` coi như `false`) trước khi gọi pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntiFlags {
    pub anti_nude: bool,
    pub anti_undo: bool,
    pub anti_danger_link: bool,
    pub anti_sticker_spam: bool,
    pub anti_link: bool,
    pub anti_spam: bool,
    pub anti_card: bool,
    pub anti_doodle: bool,
    pub anti_file: bool,
    pub anti_gif: bool,
    pub anti_join: bool,
    pub anti_location: bool,
    pub anti_other: bool,
    pub anti_photo: bool,
    pub anti_qr: bool,
    pub anti_reaction: bool,
    pub anti_sticker: bool,
    pub anti_taghide: bool,
    pub anti_video: bool,
    pub anti_voice: bool,
    pub anti_word: bool,
}

impl AntiFlags {
    /// Giá trị cờ theo key (`"anti_link"`...). Key lạ → `false`.
    pub fn get(&self, key: &str) -> bool {
        match key {
            "anti_nude" => self.anti_nude,
            "anti_undo" => self.anti_undo,
            "anti_danger_link" => self.anti_danger_link,
            "anti_sticker_spam" => self.anti_sticker_spam,
            "anti_link" => self.anti_link,
            "anti_spam" => self.anti_spam,
            "anti_card" => self.anti_card,
            "anti_doodle" => self.anti_doodle,
            "anti_file" => self.anti_file,
            "anti_gif" => self.anti_gif,
            "anti_join" => self.anti_join,
            "anti_location" => self.anti_location,
            "anti_other" => self.anti_other,
            "anti_photo" => self.anti_photo,
            "anti_qr" => self.anti_qr,
            "anti_reaction" => self.anti_reaction,
            "anti_sticker" => self.anti_sticker,
            "anti_taghide" => self.anti_taghide,
            "anti_video" => self.anti_video,
            "anti_voice" => self.anti_voice,
            "anti_word" => self.anti_word,
            _ => false,
        }
    }

    /// Đặt cờ theo key (`"anti_link"`...). Key lạ → không làm gì.
    pub fn set(&mut self, key: &str, value: bool) {
        match key {
            "anti_nude" => self.anti_nude = value,
            "anti_undo" => self.anti_undo = value,
            "anti_danger_link" => self.anti_danger_link = value,
            "anti_sticker_spam" => self.anti_sticker_spam = value,
            "anti_link" => self.anti_link = value,
            "anti_spam" => self.anti_spam = value,
            "anti_card" => self.anti_card = value,
            "anti_doodle" => self.anti_doodle = value,
            "anti_file" => self.anti_file = value,
            "anti_gif" => self.anti_gif = value,
            "anti_join" => self.anti_join = value,
            "anti_location" => self.anti_location = value,
            "anti_other" => self.anti_other = value,
            "anti_photo" => self.anti_photo = value,
            "anti_qr" => self.anti_qr = value,
            "anti_reaction" => self.anti_reaction = value,
            "anti_sticker" => self.anti_sticker = value,
            "anti_taghide" => self.anti_taghide = value,
            "anti_video" => self.anti_video = value,
            "anti_voice" => self.anti_voice = value,
            "anti_word" => self.anti_word = value,
            _ => {}
        }
    }

    /// Các key liên quan tới loại sự kiện — port `getRelevantAntiProtectionKeys`.
    pub fn relevant_keys(event_type: AntiEventType) -> &'static [&'static str] {
        match event_type {
            AntiEventType::GroupJoin => &["anti_join"],
            AntiEventType::Reaction => &["anti_reaction"],
            AntiEventType::Undo => &["anti_undo"],
            AntiEventType::Message => &[
                "anti_nude",
                "anti_danger_link",
                "anti_sticker_spam",
                "anti_link",
                "anti_spam",
                "anti_card",
                "anti_doodle",
                "anti_file",
                "anti_gif",
                "anti_location",
                "anti_other",
                "anti_photo",
                "anti_qr",
                "anti_sticker",
                "anti_taghide",
                "anti_video",
                "anti_voice",
                "anti_word",
            ],
        }
    }

    /// Có cờ nào liên quan đang bật không (fast path của `handleEvent`).
    pub fn any_relevant(&self, event_type: AntiEventType) -> bool {
        Self::relevant_keys(event_type)
            .iter()
            .any(|key| self.get(key))
    }
}

// ---------------------------------------------------------------------------
// State bền (router persist) + kết quả đăng ký vi phạm
// ---------------------------------------------------------------------------

/// Bộ đếm cảnh cáo + lịch sử join của một nhóm — BỀN, router load/save cùng
/// ThreadData (xem ghi chú đầu file). JS lưu các map này ngay trong record
/// thread (`threadData["<key>_warnings"]`, `anti_join_history`,
/// `anti_join_warnings`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntiState {
    /// `"<key>_warnings"` → uid → số lần cảnh cáo (0..3).
    /// Key vd `"anti_link_warnings"`, `"anti_nude_warnings"`.
    pub warnings: HashMap<String, HashMap<String, u8>>,
    /// uid → các mốc join (ms epoch) trong 10 phút qua.
    pub join_history: HashMap<String, Vec<u64>>,
    /// uid → số lần cảnh cáo anti-join (0..3).
    pub join_warnings: HashMap<String, u8>,
}

/// Kết quả đăng ký một lần vi phạm (port `registerAntiViolation` — phần
/// quyết định, chưa gồm việc kick: kick do router thực thi qua action).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationOutcome {
    /// Cảnh cáo lần thứ `n` (1..3). Counter đã tăng trong [`AntiState`].
    Warned(u8),
    /// Đã đủ 3 lần, lần này phải kick. Counter giữ nguyên 3; router xóa
    /// bằng action [`AntiAction::ClearWarning`] sau khi kick thành công.
    ShouldKick,
}

/// Đăng ký 1 lần vi phạm cho `uid` vào map `warnings_key` của `state`.
/// Trả [`ViolationOutcome::Warned`] (đã tăng counter, cắt map về tối đa
/// [`WARNING_MAP_MAX`] uid như JS) hoặc [`ViolationOutcome::ShouldKick`].
pub fn register_violation(
    state: &mut AntiState,
    warnings_key: &str,
    uid: &str,
) -> ViolationOutcome {
    let map = state.warnings.entry(warnings_key.to_string()).or_default();
    let current = map.get(uid).copied().unwrap_or(0).min(ANTI_NUDE_WARNING_LIMIT);
    if current < ANTI_NUDE_WARNING_LIMIT {
        let next = current + 1;
        map.insert(uid.to_string(), next);
        while map.len() > WARNING_MAP_MAX {
            let Some(oldest) = map.keys().find(|k| k.as_str() != uid).cloned() else {
                break;
            };
            map.remove(&oldest);
        }
        ViolationOutcome::Warned(next)
    } else {
        ViolationOutcome::ShouldKick
    }
}

// ---------------------------------------------------------------------------
// Tham chiếu tin nhắn (để xóa)
// ---------------------------------------------------------------------------

/// Định danh một tin nhắn cần xóa — port `buildDeleteDestination`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsgRef {
    pub cli_msg_id: String,
    pub msg_id: String,
    pub uid_from: String,
}

// ---------------------------------------------------------------------------
// Rate windows trong bộ nhớ (AntiRates)
// ---------------------------------------------------------------------------

/// Một lần ghi nhận trong cửa sổ tốc độ (kèm định danh tin để xóa loạt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateHit {
    pub at_ms: u64,
    pub target: MsgRef,
}

/// Cửa sổ tốc độ + cache quét URL + chống gọi AI trùng — CHỈ trong bộ nhớ.
/// Router giữ đúng 1 cái cho cả tiến trình (JS dùng `global.*Cache`).
#[derive(Debug, Default)]
pub struct AntiRates {
    reaction: HashMap<String, VecDeque<u64>>,
    sticker: HashMap<String, VecDeque<RateHit>>,
    spam: HashMap<String, VecDeque<RateHit>>,
    url_scan: HashMap<String, (bool, u64)>,
    nude_in_flight: HashSet<String>,
}

impl AntiRates {
    fn rate_key(thread_id: &str, user_id: &str) -> String {
        format!("{thread_id}:{user_id}")
    }

    fn prune_map<T>(map: &mut HashMap<String, VecDeque<T>>, max_keys: usize) {
        while map.len() > max_keys {
            let Some(oldest) = map.keys().next().cloned() else {
                break;
            };
            map.remove(&oldest);
        }
    }

    /// Ghi 1 reaction, trả số reaction trong 10 giây qua (sau khi cắt cũ).
    /// JS: hơn 5 → xử lý, rồi xóa entry.
    pub fn record_reaction(&mut self, thread_id: &str, user_id: &str, now_ms: u64) -> usize {
        let key = Self::rate_key(thread_id, user_id);
        let count = {
            let history = self.reaction.entry(key).or_default();
            history.retain(|at| now_ms.saturating_sub(*at) <= ANTI_REACTION_WINDOW_MS);
            history.push_back(now_ms);
            history.len()
        };
        Self::prune_map(&mut self.reaction, 10_000);
        count
    }

    /// Xóa lịch sử reaction của user (JS xóa entry sau khi chạm ngưỡng).
    pub fn clear_reaction(&mut self, thread_id: &str, user_id: &str) {
        self.reaction.remove(&Self::rate_key(thread_id, user_id));
    }

    /// Ghi 1 sticker (chỉ ghi khi đủ `cliMsgId`+`msgId` như JS). Nếu hơn 5
    /// sticker / 4 giây → trả `Some(danh sách 6 tin để xóa)` và xóa entry.
    pub fn record_sticker(
        &mut self,
        thread_id: &str,
        user_id: &str,
        now_ms: u64,
        target: Option<MsgRef>,
    ) -> Option<Vec<MsgRef>> {
        let key = Self::rate_key(thread_id, user_id);
        let (count, targets) = {
            let history = self.sticker.entry(key.clone()).or_default();
            history.retain(|hit| now_ms.saturating_sub(hit.at_ms) <= ANTI_STICKER_SPAM_WINDOW_MS);
            if let Some(target) = target {
                history.push_back(RateHit { at_ms: now_ms, target });
            }
            let count = history.len();
            let targets = if count > ANTI_STICKER_SPAM_LIMIT {
                history.iter().map(|hit| hit.target.clone()).collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            (count, targets)
        };
        Self::prune_map(&mut self.sticker, 10_000);
        if count > ANTI_STICKER_SPAM_LIMIT {
            self.sticker.remove(&key);
            Some(targets)
        } else {
            None
        }
    }

    /// Ghi 1 tin nhắn chữ. Nếu hơn 5 tin / 5 giây → trả `Some(danh sách tin
    /// để xóa)` (chỉ những tin đủ id; rỗng nghĩa là xóa tin hiện tại) và
    /// reset burst về rỗng như JS (mỗi burst chỉ sinh 1 cảnh cáo).
    pub fn record_spam(
        &mut self,
        thread_id: &str,
        user_id: &str,
        now_ms: u64,
        target: MsgRef,
    ) -> Option<Vec<MsgRef>> {
        let key = Self::rate_key(thread_id, user_id);
        let history = self.spam.entry(key.clone()).or_default();
        history.retain(|hit| now_ms.saturating_sub(hit.at_ms) <= ANTI_SPAM_WINDOW_MS);
        history.push_back(RateHit { at_ms: now_ms, target });
        if history.len() > ANTI_SPAM_LIMIT {
            let targets: Vec<MsgRef> = history
                .iter()
                .filter(|hit| !hit.target.cli_msg_id.is_empty() && !hit.target.msg_id.is_empty())
                .map(|hit| hit.target.clone())
                .collect();
            // Reset burst như JS: `cache[threadId][userId] = []`.
            history.clear();
            Some(targets)
        } else {
            if self.spam.len() > 500 {
                // JS cắt nhóm cũ nhất khi quá 500 nhóm.
                Self::prune_map(&mut self.spam, 500);
            }
            None
        }
    }

    /// URL đã quét chưa (còn hạn)? `Some(true)` = không an toàn.
    pub fn url_scan_cached(&self, url: &str, now_ms: u64) -> Option<bool> {
        match self.url_scan.get(url) {
            Some((unsafe_flag, expires_at)) if *expires_at > now_ms => Some(*unsafe_flag),
            _ => None,
        }
    }

    /// Lưu kết quả quét URL (an toàn 30s, không an toàn 120s như JS).
    pub fn url_scan_store(&mut self, url: &str, unsafe_flag: bool, now_ms: u64) {
        let ttl = if unsafe_flag { URL_SCAN_UNSAFE_TTL_MS } else { URL_SCAN_SAFE_TTL_MS };
        self.url_scan
            .insert(url.to_string(), (unsafe_flag, now_ms + ttl));
        while self.url_scan.len() > URL_SCAN_CACHE_MAX {
            let Some(oldest) = self.url_scan.keys().next().cloned() else {
                break;
            };
            self.url_scan.remove(&oldest);
        }
    }

    /// Đánh dấu đang kiểm duyệt ảnh `check_id`. Trả `false` nếu đã có một
    /// lần kiểm tra đang chạy (JS bỏ qua lần trùng).
    pub fn nude_begin(&mut self, check_id: &str) -> bool {
        self.nude_in_flight.insert(check_id.to_string())
    }

    /// Kết thúc kiểm duyệt ảnh `check_id` (router gọi trong `finally`,
    /// kể cả khi AI lỗi — xem [`apply_ai_verdict`]).
    pub fn nude_end(&mut self, check_id: &str) {
        self.nude_in_flight.remove(check_id);
    }
}

// ---------------------------------------------------------------------------
// Chống lặp tin bot tự gửi (AntiSelfEcho) — port antiSelfEchoes của JS
// ---------------------------------------------------------------------------

/// Ghi nhớ tin Anti vừa gửi để không kiểm duyệt lại chính nó (TTL 5 phút).
/// Router gọi [`AntiSelfEcho::remember`] mỗi khi thực thi một action gửi
/// tin (payload đã gửi, cộng response nếu có), và
/// [`AntiSelfEcho::forget`] nếu gửi lỗi — y hệt `sendAntiAction` của JS.
#[derive(Debug, Default)]
pub struct AntiSelfEcho {
    entries: HashMap<String, u64>,
}

impl AntiSelfEcho {
    fn prune(&mut self, now_ms: u64) {
        self.entries.retain(|_, expires_at| *expires_at > now_ms);
        while self.entries.len() > ANTI_SELF_ECHO_LIMIT {
            let Some(oldest) = self.entries.keys().next().cloned() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// Các echo key của một payload (port `echoKeysFromPayload`).
    pub fn keys_for(thread_id: &str, payload: &Value) -> Vec<String> {
        let mut keys = Vec::new();
        echo_keys_visit(thread_id, payload, 0, &mut keys);
        keys.sort();
        keys.dedup();
        keys
    }

    /// Ghi nhớ echo key của payload, trả danh sách key (để `forget` khi lỗi).
    pub fn remember(&mut self, thread_id: &str, payload: &Value, now_ms: u64) -> Vec<String> {
        let keys = Self::keys_for(thread_id, payload);
        self.prune(now_ms);
        let expires_at = now_ms + ANTI_SELF_ECHO_TTL_MS;
        for key in &keys {
            self.entries.insert(key.clone(), expires_at);
        }
        keys
    }

    /// Quên các key (gửi lỗi → không ghi nhớ, như JS).
    pub fn forget(&mut self, keys: &[String]) {
        for key in keys {
            self.entries.remove(key);
        }
    }

    /// Tin đến có phải do Anti tự gửi không (khớp thì XÓA key đã dùng).
    pub fn is_echo(&mut self, thread_id: &str, data: &Value, now_ms: u64) -> bool {
        if thread_id.is_empty() {
            return false;
        }
        self.prune(now_ms);
        let mut matched = false;
        for key in Self::keys_for(thread_id, data) {
            if self.entries.remove(&key).is_some() {
                matched = true;
            }
        }
        matched
    }

    /// Tin gốc trong cache có phải do Anti tự gửi không — chỉ so ID
    /// (`msgId`/`cliMsgId`), không so text (port
    /// `isAntiGeneratedCachedMessage`).
    pub fn is_cached_echo(&mut self, thread_id: &str, cached: &Value, now_ms: u64) -> bool {
        if thread_id.is_empty() {
            return false;
        }
        self.prune(now_ms);
        let mut matched = false;
        for field in ["msgId", "cliMsgId"] {
            let Some(value) = cached.get(field).and_then(|v| v.as_str()) else {
                continue;
            };
            let key = format!("{thread_id}:{field}:{}", normalize_echo_text(value));
            if self.entries.remove(&key).is_some() {
                matched = true;
            }
        }
        matched
    }
}

/// Chuẩn hóa text cho echo key: gộp khoảng trắng, trim, lowercase.
pub fn normalize_echo_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = true;
    for ch in value.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn echo_keys_visit(thread_id: &str, value: &Value, depth: usize, keys: &mut Vec<String>) {
    if depth > 5 {
        return;
    }
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                keys.push(format!("{thread_id}:url:{}", normalize_echo_text(trimmed)));
            } else {
                keys.push(format!("{thread_id}:text:{}", normalize_echo_text(trimmed)));
            }
        }
        Value::Array(items) => {
            for item in items {
                echo_keys_visit(thread_id, item, depth + 1, keys);
            }
        }
        Value::Object(map) => {
            for field in ["msg", "text", "title", "description", "href", "url", "link", "videoUrl", "voiceUrl"] {
                if let Some(v) = map.get(field) {
                    echo_keys_visit(thread_id, v, depth + 1, keys);
                }
            }
            for field in ["msgId", "cliMsgId"] {
                if let Some(v) = map.get(field).and_then(|x| x.as_str()) {
                    let normalized = normalize_echo_text(v);
                    if !normalized.is_empty() {
                        keys.push(format!("{thread_id}:{field}:{normalized}"));
                    }
                }
            }
            for field in ["message", "attachment", "attachments", "data", "content"] {
                if let Some(v) = map.get(field) {
                    echo_keys_visit(thread_id, v, depth + 1, keys);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Thu hồi chủ động (IntentionalRecall) — port core/runtime/intentionalRecall.js
// ---------------------------------------------------------------------------

/// Các lần thu hồi chủ động do lệnh khác thực hiện (game/card thu hồi tin
/// của bot). Anti-Recall bỏ qua các id này (TTL 10 phút, tối đa 10000).
#[derive(Debug, Default)]
pub struct IntentionalRecall {
    entries: HashMap<String, u64>,
}

impl IntentionalRecall {
    fn key(thread_id: &str, cli_msg_id: &str) -> String {
        format!("{}\u{0}{}", thread_id.trim(), cli_msg_id.trim())
    }

    /// Đăng ký một lần thu hồi chủ động (router gọi khi recall hộ lệnh khác).
    pub fn remember(&mut self, thread_id: &str, cli_msg_id: &str, now_ms: u64) {
        let key = Self::key(thread_id, cli_msg_id);
        if key.trim().is_empty() || cli_msg_id.trim().is_empty() {
            return;
        }
        self.entries.insert(key, now_ms + INTENTIONAL_RECALL_TTL_MS);
        while self.entries.len() > INTENTIONAL_RECALL_MAX {
            let Some(oldest) = self.entries.keys().next().cloned() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// Sự kiện undo này có phải thu hồi chủ động không.
    pub fn is_intentional(&mut self, thread_id: &str, cli_msg_id: &str, now_ms: u64) -> bool {
        let key = Self::key(thread_id, cli_msg_id);
        match self.entries.get(&key) {
            Some(expires_at) if *expires_at > now_ms => true,
            Some(_) => {
                self.entries.remove(&key);
                false
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Helper đọc Value (port các hàm thuần trong anti.js)
// ---------------------------------------------------------------------------

fn v_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}

fn v_bool(value: &Value, key: &str) -> bool {
    value.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Độ dài chuỗi theo đơn vị UTF-16 (JS `String.length`).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Cắt chuỗi theo vị trí/độ dài UTF-16 như JS (`text.slice(pos, pos+len)`).
/// Trả `None` khi ngoài biên.
pub fn utf16_slice(text: &str, pos: usize, len: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = pos.checked_add(len)?;
    if end > units.len() {
        return None;
    }
    String::from_utf16(&units[pos..end]).ok()
}

/// Loại tin nhắn — port `getMessageKind`. Trả `None` khi không xác định
/// được loại (JS trả `null` khi `msgType` rỗng).
pub fn get_message_kind(data: &Value) -> Option<&'static str> {
    let msg_type = v_str(data, "msgType").unwrap_or("").to_lowercase();
    let content = data.get("content").filter(|v| v.is_object()).cloned().unwrap_or(Value::Null);
    let action = v_str(&content, "action").unwrap_or("").to_lowercase();
    let mime = ["mimeType", "mime_type", "contentType"]
        .iter()
        .find_map(|k| v_str(&content, k))
        .unwrap_or("")
        .to_lowercase();
    let hints = ["type", "subType", "category", "kind", "fileType"]
        .iter()
        .map(|k| v_str(&content, k).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let content_href = v_str(&content, "href").unwrap_or("").to_lowercase();

    if msg_type.contains("qr")
        || v_bool(&content, "isQr")
        || v_bool(&content, "isQR")
        || v_bool(&content, "qrCode")
        || has_qr_token(&hints)
    {
        return Some("qr");
    }
    if msg_type.contains("doodle")
        || action.contains("doodle")
        || hints.contains("doodle")
        || v_bool(&content, "isDoodle")
    {
        return Some("doodle");
    }
    if (msg_type == "chat.recommended" && action == "recommended.user")
        || msg_type.contains("card")
        || hints.contains("contact_card")
    {
        return Some("card");
    }
    if msg_type == "share.file" || msg_type.contains(".file") || hints.contains("file") {
        return Some("file");
    }
    if msg_type.contains("gif")
        || mime == "image/gif"
        || hints.contains("gif")
        || content_href.split('?').next().unwrap_or("").ends_with(".gif")
    {
        return Some("gif");
    }
    if msg_type.contains("location")
        || msg_type.contains("map")
        || hints.contains("location")
        || ((content.get("lat").is_some() || content.get("latitude").is_some())
            && (content.get("lng").is_some()
                || content.get("long").is_some()
                || content.get("longitude").is_some()))
    {
        return Some("location");
    }
    if msg_type.contains("video") || mime.starts_with("video/") {
        return Some("video");
    }
    if msg_type.contains("voice") || mime.starts_with("audio/") {
        return Some("voice");
    }
    if msg_type.contains("sticker") {
        return Some("sticker");
    }
    if msg_type.contains("photo") || msg_type.contains("image") || mime.starts_with("image/") {
        return Some("photo");
    }
    if msg_type == "webchat"
        || msg_type == "chat.text"
        || msg_type == "text"
        || msg_type.contains("text")
        || (msg_type.is_empty() && data.get("content").map(|v| v.is_string()).unwrap_or(false))
    {
        return Some("text");
    }
    if msg_type.contains("unknown")
        || msg_type.contains("unsupported")
        || msg_type.contains("error")
        || msg_type.contains("bug")
    {
        return Some("other");
    }
    if msg_type.is_empty() {
        return None;
    }
    Some("other")
}

/// `qr` xuất hiện như một token (đầu/cuối chuỗi hoặc kẹp bởi `. _ - space`).
fn has_qr_token(hints: &str) -> bool {
    let lower = hints.to_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 2 <= bytes.len() {
        if &lower[i..i + 2] == "qr" {
            let before_ok = i == 0 || matches!(bytes[i - 1], b'.' | b'_' | b' ' | b'-');
            let after_ok = i + 2 == bytes.len() || matches!(bytes[i + 2], b'.' | b'_' | b' ' | b'-');
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Có phải tin nhắn ảnh không (port `isPhotoMessage`).
pub fn is_photo_message(data: &Value) -> bool {
    let msg_type = v_str(data, "msgType").unwrap_or("").to_lowercase();
    msg_type == "chat.photo" || msg_type == "chat.image" || msg_type.contains("photo")
}

/// Có phải tin nhắn sticker không (port `isStickerMessage`).
pub fn is_sticker_message(data: &Value) -> bool {
    let msg_type = v_str(data, "msgType").unwrap_or("").to_lowercase();
    msg_type == "chat.sticker" || msg_type == "sticker" || msg_type.ends_with(".sticker")
}

/// Text thuần của tin nhắn — port `extractPlainMessageText`.
pub fn extract_plain_text(data: &Value) -> String {
    let content = data.get("content");
    if let Some(text) = content.and_then(|v| v.as_str()) {
        return text.to_string();
    }
    if let Some(obj) = content.filter(|v| v.is_object()) {
        for key in ["title", "text", "description", "msg"] {
            if let Some(text) = v_str(obj, key) {
                return text.to_string();
            }
        }
    }
    v_str(data, "text").unwrap_or("").to_string()
}

/// URL của ảnh trong tin nhắn — port `getImageUrl`.
/// Field bám bộ key URL ảnh của codebase (`parse_quote` trong commands):
/// `photoUrl` (string hoặc OBJECT `{oriUrl, normalUrl, ...}`), `oriUrl`,
/// `normalUrl`, `hdUrl`, `href`, `url`, `src`, `thumbUrl`/`thumb` (chỉ
/// fallback — thumbnail mờ làm mất QR), `attach` (object hoặc chuỗi
/// JSON), `attachments[]`. Trước đây chỉ đọc
/// `href|url|imageUrl|image_url|src` nên ảnh nào URL nằm ở các field
/// kia không bao giờ được anti_qr quét hay antinude kiểm duyệt — lặng
/// lẽ Pass. `content` là chuỗi JSON thì parse thử (một số frame Zalo).
pub fn get_image_url(data: &Value) -> Option<String> {
    let content = data.get("content")?;
    let url = image_url_from_content(content)
        .or_else(|| data.get("attach").and_then(image_url_from_value));
    url
}

/// URL ảnh từ `content` của tin nhắn (object hoặc chuỗi JSON).
pub fn image_url_from_content(content: &Value) -> Option<String> {
    let owned;
    let content = match content {
        Value::Object(_) => content,
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) if v.is_object() => {
                owned = v;
                &owned
            }
            _ => return None,
        },
        _ => return None,
    };
    image_url_from_value(content)
}

/// URL ảnh từ một object/chuỗi JSON chứa các field URL ảnh Zalo.
/// Đọc `attach` (object/chuỗi JSON) và `attachments[]` nữa.
fn image_url_from_value(value: &Value) -> Option<String> {
    let owned;
    let value = match value {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) if v.is_object() => {
                owned = v;
                &owned
            }
            _ => return None,
        },
        Value::Object(_) => value,
        _ => return None,
    };
    if let Some(url) = pick_image_url(value) {
        return Some(url);
    }
    if let Some(attach) = value.get("attach") {
        if let Some(url) = image_url_from_value(attach) {
            return Some(url);
        }
    }
    if let Some(attachments) = value.get("attachments").and_then(|v| v.as_array()) {
        for attachment in attachments {
            if let Some(url) = image_url_from_value(attachment) {
                return Some(url);
            }
        }
    }
    None
}

/// Quét các field URL ảnh trong 1 object — ORIGINAL trước: photoUrl →
/// oriUrl → normalUrl → hdUrl → href → url/src → thumbUrl/thumb cuối
/// cùng (chỉ fallback). Khác `parse_quote` (quote) ở chỗ `href` xếp
/// TRƯỚC thumb: trong tin trực tiếp `href` là ảnh gốc còn `thumb*` chỉ
/// là thumbnail — QR decode/AI nude cần ảnh gốc, thumbnail mờ có thể
/// làm mất QR. `photoUrl` có thể là chuỗi hoặc object
/// `{oriUrl, normalUrl, ...}`.
fn pick_image_url(obj: &Value) -> Option<String> {
    const FIELDS: [&str; 11] = [
        "photoUrl", "imageUrl", "oriUrl", "normalUrl", "hdUrl", "href", "url", "src",
        "image_url", "thumbUrl", "thumb",
    ];
    for field in FIELDS {
        let Some(v) = obj.get(field) else {
            continue;
        };
        match v {
            Value::String(url) => {
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Some(url.to_string());
                }
            }
            Value::Object(_) => {
                // vd `"photoUrl": {"normalUrl": "...", "oriUrl": "..."}`.
                if let Some(url) = pick_image_url(v) {
                    return Some(url);
                }
            }
            _ => {}
        }
    }
    None
}

/// Tìm các URL `http(s)://...` trong một đoạn text (thay cho regex
/// `/https?:\/\/[^\s<>"']+/gi` của JS).
fn find_urls_in_text(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut search_from = 0;
    loop {
        let rest = &lower[search_from..];
        let http_pos = rest.find("http://");
        let https_pos = rest.find("https://");
        let Some(start_rel) = [http_pos, https_pos].into_iter().flatten().min() else {
            break;
        };
        let start = search_from + start_rel;
        let mut end = start;
        for (idx, ch) in text[start..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'') {
                break;
            }
            end = start + idx + ch.len_utf8();
        }
        if end > start {
            out.push(text[start..end].to_string());
        }
        search_from = end.max(start + 1);
    }
    out
}

/// Kiểm tra URL http(s) hợp lệ tối thiểu (thay `new URL()` của JS).
fn is_valid_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty()
        && !authority.chars().any(|c| c.is_whitespace() || (c as u32) < 0x20)
}

/// Trích URL từ tin nhắn — port `extractMessageUrls` (giữ nguyên URL đã
/// gửi, chỉ cắt dấu câu cuối, khử trùng, giữ thứ tự).
pub fn extract_message_urls(data: &Value) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    for key in ["content", "propertyExt", "quote", "href", "msg", "text"] {
        if let Some(value) = data.get(key) {
            collect_urls_from_value(value, 0, &mut candidates);
        }
    }
    if v_str(data, "msgType") == Some("chat.recommended") {
        if let Some(content) = data.get("content").filter(|v| v.is_object()) {
            if v_str(content, "action") == Some("recommended.link") {
                if let Some(href) = v_str(content, "href") {
                    candidates.push(href.to_string());
                }
            }
        }
    }

    let mut urls: Vec<String> = Vec::new();
    for raw in candidates {
        let trimmed = raw
            .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'))
            .trim_end_matches(|c: char| matches!(c, ')' | '}' | ']'));
        if !trimmed.to_ascii_lowercase().starts_with("http://")
            && !trimmed.to_ascii_lowercase().starts_with("https://")
        {
            continue;
        }
        if !is_valid_http_url(trimmed) {
            continue;
        }
        if !urls.iter().any(|u| u == trimmed) {
            urls.push(trimmed.to_string());
        }
    }
    urls
}

fn collect_urls_from_value(value: &Value, depth: usize, out: &mut Vec<String>) {
    if depth > 6 {
        return;
    }
    match value {
        Value::String(text) => out.extend(find_urls_in_text(text)),
        Value::Array(items) => {
            for item in items {
                collect_urls_from_value(item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            const FIELDS: [&str; 11] = [
                "href", "url", "link", "src", "oriUrl", "ori_url", "text", "title",
                "description", "content", "msg",
            ];
            for field in FIELDS {
                if let Some(v) = map.get(field) {
                    collect_urls_from_value(v, depth + 1, out);
                }
            }
            for (field, v) in map {
                if FIELDS.contains(&field.as_str()) {
                    continue;
                }
                if matches!(v, Value::String(_) | Value::Array(_) | Value::Object(_)) {
                    collect_urls_from_value(v, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

/// Có phải link mời nhóm Zalo (`zalo.me/g/...`) không — port
/// `isGroupInviteUrl`. Link mời nhóm luôn bị coi là không an toàn.
pub fn is_group_invite_url(raw_url: &str) -> bool {
    let lower = raw_url.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host != "zalo.me" {
        return false;
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    let Some(group) = path.strip_prefix("/g/") else {
        return false;
    };
    let group = group.strip_suffix('/').unwrap_or(group);
    !group.is_empty()
        && group
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Payload lỗi / không được Zalo hỗ trợ — port `isMalformedAntiPayload`.
pub fn is_malformed_payload(data: &Value) -> bool {
    let msg_type = v_str(data, "msgType").unwrap_or("").to_lowercase();
    let parts: Vec<&str> = msg_type.split(['.', '_', '-']).collect();
    if parts
        .iter()
        .any(|p| matches!(*p, "unknown" | "unsupported" | "error" | "bug"))
    {
        return true;
    }
    if let Some(content) = data.get("content").filter(|v| v.is_object()) {
        if v_bool(content, "error") || v_bool(content, "unsupported") || v_bool(content, "malformed") {
            return true;
        }
    }
    false
}

/// Có mention ẩn / sai vị trí không — port `hasHiddenMention`.
/// Vị trí `pos`/`len` tính theo đơn vị UTF-16 như JS.
pub fn has_hidden_mention(data: &Value) -> bool {
    let content = data.get("content").filter(|v| v.is_object());
    let mentions = data
        .get("mentions")
        .and_then(|v| v.as_array())
        .or_else(|| content.and_then(|c| c.get("mentions")).and_then(|v| v.as_array()));
    let Some(mentions) = mentions else {
        return false;
    };
    let text = extract_plain_text(data);
    let text_len = utf16_len(&text);
    mentions.iter().any(|mention| {
        let Some(obj) = mention.as_object() else {
            return true;
        };
        if v_bool(mention, "hidden") || v_bool(mention, "isHidden") {
            return true;
        }
        if v_str(mention, "visibility") == Some("hidden") {
            return true;
        }
        let pos = obj.get("pos").and_then(|v| v.as_i64());
        let len = obj.get("len").and_then(|v| v.as_i64());
        let (Some(pos), Some(len)) = (pos, len) else {
            return true;
        };
        if pos < 0 || len <= 0 || pos as usize + len as usize > text_len {
            return true;
        }
        match utf16_slice(&text, pos as usize, len as usize) {
            Some(slice) => !slice.contains('@'),
            None => true,
        }
    })
}

// ---------------------------------------------------------------------------
// Từ cấm (anti_word)
// ---------------------------------------------------------------------------

/// Chuẩn hóa từ để so khớp — port `normalizeAntiWord`: lowercase, NFC,
/// `đ`→`d`, ký tự không phải chữ/số → khoảng trắng. Giữ dấu thanh để
/// `"đĩ"` không biến thành `"di"` rồi chặn nhầm từ `"đi"`.
pub fn normalize_anti_word(value: &str) -> String {
    let lowered = value.to_lowercase();
    let nfc: String = lowered.nfc().collect();
    let replaced = nfc.replace('đ', "d");
    let mut out = String::with_capacity(replaced.len());
    let mut last_space = true;
    for ch in replaced.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// 11 từ cấm mặc định trong JS (chưa tính file `badwords.txt`).
pub fn default_badwords() -> Vec<String> {
    [
        "địt", "đụ", "lồn", "cặc", "buồi", "đéo", "đĩ", "fuck", "shit", "bitch", "asshole",
    ]
    .iter()
    .map(|w| normalize_anti_word(w))
    .collect()
}

/// Đọc thêm từ cấm từ file (vd `assets/spam/badwords.txt`): mỗi dòng 1
/// từ/cụm, bỏ dòng trống và dòng bắt đầu bằng `#`. Đọc lỗi → chỉ dùng
/// danh sách mặc định (JS chỉ warn).
pub fn load_badwords_file(path: &str) -> Vec<String> {
    let mut words = default_badwords();
    if let Ok(content) = std::fs::read_to_string(path) {
        for line in content.lines() {
            let value = line.trim();
            if value.is_empty() || value.starts_with('#') {
                continue;
            }
            let normalized = normalize_anti_word(value);
            if !normalized.is_empty() && !words.contains(&normalized) {
                words.push(normalized);
            }
        }
    }
    words
}

/// Tìm từ cấm trong tin nhắn — port `findAntiBadWord`: so khớp cả từ
/// (đệm khoảng trắng 2 đầu), trả từ cấm đầu tiên gặp.
pub fn find_bad_word(data: &Value, badwords: &[String]) -> Option<String> {
    let text = format!(" {} ", normalize_anti_word(&extract_plain_text(data)));
    if text.trim().is_empty() {
        return None;
    }
    for word in badwords {
        if text.contains(&format!(" {word} ")) {
            return Some(word.clone());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Mention trong thông báo + format thời gian vi-VN
// ---------------------------------------------------------------------------

/// Một mention trong thông báo Anti — `pos`/`len` theo đơn vị UTF-16 như JS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeMention {
    pub pos: usize,
    pub len: usize,
    pub uid: String,
}

/// Tạo text thông báo kèm mention — port `createMentionMessage`: template
/// chứa `{member}` được thay bằng `@` + tên; `pos` là vị trí UTF-16 của
/// `{member}` trong template.
pub fn mention_message(template: &str, name: &str, uid: &str) -> (String, Vec<NoticeMention>) {
    let display = if name.is_empty() { "Bạn" } else { name };
    let marker = format!("@{display}");
    let Some(byte_pos) = template.find("{member}") else {
        return (template.to_string(), Vec::new());
    };
    let pos = utf16_len(&template[..byte_pos]);
    let len = utf16_len(&marker);
    let text = template.replacen("{member}", &marker, 1);
    let mentions = if uid.is_empty() {
        Vec::new()
    } else {
        vec![NoticeMention { pos, len, uid: uid.to_string() }]
    };
    (text, mentions)
}

/// Format timestamp (ms epoch) kiểu `toLocaleString("vi-VN", { timeZone:
/// "Asia/Ho_Chi_Minh" })` của JS: `DD/MM/YYYY, HH:MM:SS`.
/// Tính tay (civil-from-days), không cần chrono.
pub fn format_vn_timestamp(ms: u64) -> String {
    let secs = ms / 1000 + 7 * 3600;
    let days = (secs / 86_400) as i64;
    let secs_of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:02}/{:02}/{:04}, {:02}:{:02}:{:02}",
        day,
        month,
        year,
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

/// Thuật toán civil-from-days (Howard Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Text khôi phục tin thu hồi — port `formatUndoMessage`.
pub fn format_undo_message(name: &str, time_send_ms: u64, time_undo_ms: u64, content: &str) -> String {
    format!(
        "👤 {} đã thu hồi tin nhắn sau...\n⏰ Thời gian gửi: {}\n🔔 Thời gian thu hồi: {}\n📝 Nội Dung: {}",
        name,
        format_vn_timestamp(time_send_ms),
        format_vn_timestamp(time_undo_ms),
        content
    )
}

// ---------------------------------------------------------------------------
// Đầu vào / kết quả / các bước (AntiAction)
// ---------------------------------------------------------------------------

/// Loại sự kiện Anti xử lý — `event_type` trong `anti.js`
/// (`"message"` | `"undo"` | `"reaction"` | `"group_event"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntiEventType {
    Message,
    Reaction,
    Undo,
    GroupJoin,
}

/// Đầu vào một lần chạy pipeline. Router/listen chuẩn bị trước khi gọi:
/// - `bot_role`: kết quả `getBotGroupRole` (router cache theo nhóm; chỉ
///   resolve khi [`AntiFlags::any_relevant`] là `true`).
/// - `cached_undo`: tin gốc tra từ map tin nhắn trong bộ nhớ theo
///   `cliMsgId` (chỉ cho sự kiện undo).
/// - `badwords`: danh sách từ cấm đã normalize (router load 1 lần lúc
///   khởi động bằng [`load_badwords_file`]).
pub struct AntiInput<'a> {
    pub event_type: AntiEventType,
    /// Event Zalo thô: `{threadId, type/isGroup, isSelf, data: {...}}`.
    pub event: &'a Value,
    /// Có phải nhóm không (router lấy từ kênh listen; undo lấy từ
    /// `isGroup` của payload).
    pub is_group: bool,
    pub flags: &'a AntiFlags,
    pub state: &'a mut AntiState,
    pub rates: &'a mut AntiRates,
    pub echo: &'a mut AntiSelfEcho,
    pub recall: &'a mut IntentionalRecall,
    pub bot_role: BotRole,
    /// Id tài khoản bot (để bỏ qua chính nó khi join / nhận diện tin bot).
    pub bot_own_id: &'a str,
    /// `config.allow_self_anti` (JS mặc định `false` → bỏ qua tin bot gửi).
    pub allow_self_anti: bool,
    pub cached_undo: Option<&'a Value>,
    pub badwords: &'a [String],
    /// Thời điểm hiện tại (ms epoch) — để test được, không gọi clock.
    pub now_ms: u64,
}

/// Kết quả một lần chạy pipeline.
#[derive(Debug)]
pub enum AntiOutcome {
    /// Local rule matched in observe-only mode. Never contains message content.
    Observed { rule: String },
    /// Không làm gì. `reason` để log (giống `logAntiSkip` của JS).
    /// `state_changed=true` nghĩa là [`AntiState`] đã đổi (vd join lần đầu
    /// chỉ ghi lịch sử) — router vẫn cần lưu state.
    Ignore {
        reason: &'static str,
        state_changed: bool,
    },
    /// Thực thi các bước theo thứ tự. Router thực thi xong thì lưu
    /// [`AntiState`] nếu `state_changed` (nên lưu TRƯỚC khi gửi notice để
    /// khớp JS: `registerAntiViolation` lưu counter trước khi báo).
    Actions {
        actions: Vec<AntiAction>,
        state_changed: bool,
    },
    /// Cần quét URL bằng Zalo `scanURL` rồi gọi [`apply_url_scan`].
    /// Router dùng [`AntiRates::url_scan_cached`]/[`AntiRates::url_scan_store`]
    /// để khỏi quét trùng (an toàn 30s, không an toàn 120s).
    NeedUrlScan(PendingUrlScan),
    /// Cần kiểm duyệt ảnh bằng OpenAI Moderations rồi gọi
    /// [`apply_ai_verdict`].
    NeedAiCheck(PendingAiCheck),
    /// Cần tải ảnh + giải mã QR rồi gọi [`apply_qr_verdict`].
    NeedQrDecode(PendingQrDecode),
}

/// Chờ quét URL: danh sách URL cần quét (theo thứ tự trong tin).
#[derive(Debug, Clone)]
pub struct PendingUrlScan {
    pub urls: Vec<String>,
}

/// Chờ kiểm duyệt ảnh AI.
#[derive(Debug, Clone)]
pub struct PendingAiCheck {
    pub image_url: String,
    pub check_id: String,
}

/// Chờ giải mã QR trong ảnh.
#[derive(Debug, Clone)]
pub struct PendingQrDecode {
    pub image_url: String,
}

/// Một vi phạm đã phát hiện, chờ thực thi (xóa + cảnh cáo/kick).
#[derive(Debug, Clone)]
pub struct PendingViolation {
    /// Key map cảnh cáo, vd `"anti_link_warnings"`.
    pub warning_key: String,
    /// Lý do vi phạm (đã gồm chi tiết như từ cấm / URL).
    pub reason: String,
    /// Các tin cần xóa (rỗng → xóa tin hiện tại).
    pub delete_targets: Vec<MsgRef>,
    pub user_id: String,
    pub user_name: String,
}

/// Một bước router/listen phải thi hành. Thứ tự trong `Vec` là thứ tự
/// thực thi; nếu một bước xóa/kick thất bại thì router dừng và KHÔNG áp
/// dụng các bước dọn state sau nó (xem từng variant).
#[derive(Debug, Clone)]
pub enum AntiAction {
    /// Xóa tin nhắn trong nhóm. `bot_authored=true` → tin do bot gửi, phải
    /// dùng endpoint undo (và đăng ký intentional recall) như JS.
    DeleteMessage {
        thread_id: String,
        target: MsgRef,
        bot_authored: bool,
    },
    /// Kick thành viên khỏi nhóm (`removeUserFromGroup`).
    KickMember { thread_id: String, user_id: String },
    /// Xóa bộ đếm cảnh cáo sau khi kick thành công — CHỈ áp dụng khi
    /// [`AntiAction::KickMember`] ngay trước đó thành công (kick lỗi thì
    /// giữ counter = 3 để thử lại lần sau, như JS).
    ClearWarning { warnings_key: String, user_id: String },
    /// Xóa lịch sử + cảnh cáo anti-join sau khi kick thành công (như trên).
    ClearJoinRecord { user_id: String },
    /// Gửi text thường (đã thay `{member}` + mentions nếu có).
    SendText {
        thread_id: String,
        text: String,
        mentions: Vec<NoticeMention>,
    },
    /// Gửi thông báo vi phạm — render SAU khi xóa/kick xong bằng
    /// [`render_violation_notice`] (text phụ thuộc kết quả xóa/kick).
    SendViolationNotice {
        thread_id: String,
        data: ViolationNoticeData,
    },
    /// Gửi thông báo AI phát hiện ảnh 18+ — render sau khi xóa/kick xong
    /// bằng [`render_nude_notice`].
    SendNudeNotice {
        thread_id: String,
        data: NudeNoticeData,
    },
    /// Gửi thông báo anti-join — render sau khi kick xong (nếu có) bằng
    /// [`render_join_notice`].
    SendJoinNotice {
        thread_id: String,
        data: JoinNoticeData,
    },
    /// Gửi thông báo spam reaction — render sau khi kick xong (nếu có)
    /// bằng [`render_reaction_notice`].
    SendReactionNotice {
        thread_id: String,
        data: ReactionNoticeData,
    },
    /// Khôi phục tin thu hồi: text (router đặt `recallAfterMs=0` để nội
    /// dung khôi phục không bị tự thu hồi lại — như `sendAntiUndo*`).
    SendRestoreText { thread_id: String, text: String },
    /// Khôi phục ảnh đã thu hồi (router tải ảnh rồi gửi kèm text).
    SendRestorePhoto {
        thread_id: String,
        text: String,
        image_url: String,
    },
    /// Khôi phục video đã thu hồi (text gửi riêng bằng `SendRestoreText`).
    SendRestoreVideo {
        thread_id: String,
        video_url: String,
        thumbnail_url: Option<String>,
        duration: u32,
        width: u32,
        height: u32,
    },
    /// Khôi phục sticker đã thu hồi (text gửi riêng bằng `SendRestoreText`).
    SendRestoreSticker {
        thread_id: String,
        sticker_id: String,
        cate_id: i64,
        sticker_type: i64,
    },
    /// Khôi phục voice đã thu hồi (text gửi riêng bằng `SendRestoreText`).
    SendRestoreVoice { thread_id: String, voice_url: String },
    /// Khôi phục link đã thu hồi (text đã gồm tiêu đề, gửi kèm link).
    SendRestoreLink {
        thread_id: String,
        text: String,
        link: String,
    },
    /// Khôi phục danh thiếp đã thu hồi (text gửi riêng bằng `SendRestoreText`).
    SendRestoreCard { thread_id: String, user_id: String },
    /// Khôi phục file/gif đã thu hồi (router tải file rồi gửi kèm text;
    /// `file_name_hint` là gợi ý tên file, router ưu tiên tên trong header
    /// `content-disposition` như JS).
    SendRestoreFile {
        thread_id: String,
        text: String,
        file_url: String,
        file_name_hint: String,
    },
    /// Ghi tin đã thu hồi vào lịch sử nhóm (để `/antirecall xem` đọc lại)
    /// — router/listen thực thi bằng `Router::record_recall`, không gửi
    /// gì về nhóm. `undo_flow` đẩy action này ĐẦU danh sách để lịch sử
    /// được ghi ngay cả khi bước gửi khôi phục sau đó lỗi mạng.
    RecordRecall { msg: RecalledMessage },
}

/// Kết quả thực thi các lệnh xóa — router điền sau khi chạy xong các
/// [`AntiAction::DeleteMessage`] trong plan.
#[derive(Debug, Clone, Default)]
pub struct DeleteReport {
    pub attempted: usize,
    pub deleted: usize,
    pub first_error: Option<String>,
}

/// Kết quả thực thi kick — router điền sau khi chạy [`AntiAction::KickMember`].
#[derive(Debug, Clone, Default)]
pub struct KickReport {
    pub attempted: bool,
    pub succeeded: bool,
    pub error: Option<String>,
}

/// Dòng ghi chú khi xóa lỗi — port `deleteNote` của JS.
pub fn delete_failure_note(deleted: usize, total: usize, err: &str) -> String {
    format!("⚠️ Bot xóa/thu hồi được {deleted}/{total} tin; {err}")
}

/// Dữ liệu để render thông báo vi phạm sau khi xóa/kick xong.
#[derive(Debug, Clone)]
pub struct ViolationNoticeData {
    pub member_name: String,
    pub member_uid: String,
    pub reason: String,
    /// Tin vi phạm do chính bot gửi (chỉ thu hồi, không cảnh cáo/kick).
    pub bot_authored: bool,
    /// `Some(n)`: cảnh cáo lần n/3. `None` khi `should_kick` hoặc bot gửi.
    pub warned_count: Option<u8>,
    /// `true`: đã đủ 3 lần, lần này kick.
    pub should_kick: bool,
    /// Lỗi lưu counter (router điền nếu lưu [`AntiState`] thất bại; chỉ có
    /// nghĩa khi `warned_count` là `Some` — JS không kick khi chưa lưu được
    /// cảnh cáo).
    pub persist_error: Option<String>,
}

/// Render thông báo vi phạm — port phần notice trong `enforceAntiViolation`.
/// Trả `(text đã thay {member}, mentions)`.
pub fn render_violation_notice(
    data: &ViolationNoticeData,
    delete: &DeleteReport,
    kick: &KickReport,
) -> (String, Vec<NoticeMention>) {
    if data.bot_authored {
        let delete_note = match &delete.first_error {
            Some(err) => delete_failure_note(delete.deleted, delete.attempted, err),
            None => "Đã thu hồi tin nhắn thử nghiệm.".to_string(),
        };
        let template = format!(
            "🚫 {{member}}, {}\n{} Bỏ qua cảnh cáo và không kick tài khoản bot.",
            data.reason, delete_note
        );
        return mention_message(&template, &data.member_name, &data.member_uid);
    }

    let warning_note = if let Some(pe) = &data.persist_error {
        format!("⚠️ Chưa lưu được cảnh cáo nên bot chưa kick: {pe}")
    } else if data.should_kick {
        if kick.attempted && !kick.succeeded {
            "⚠️ Đã đủ 3 lần cảnh cáo; bot thử kick nhưng Zalo từ chối kick thành viên. Bot sẽ thử lại khi thành viên tái phạm.".to_string()
        } else {
            "⛔ Đã đủ 3 lần cảnh cáo. Vi phạm lần thứ 4, bot đã kick thành viên.".to_string()
        }
    } else if let Some(n) = data.warned_count {
        format!("⚠️ Cảnh cáo lần {n}/3. Sau 3 lần cảnh cáo, vi phạm lần thứ 4 sẽ bị kick.")
    } else {
        String::new()
    };
    let mut template = format!("🚫 {{member}}, {}\n{}", data.reason, warning_note);
    if let Some(err) = &delete.first_error {
        template.push('\n');
        template.push_str(&delete_failure_note(delete.deleted, delete.attempted, err));
    }
    mention_message(&template, &data.member_name, &data.member_uid)
}

/// Dữ liệu để render thông báo AI phát hiện ảnh 18+.
#[derive(Debug, Clone)]
pub struct NudeNoticeData {
    pub member_name: String,
    pub member_uid: String,
    /// `round(score * 100)` từ OpenAI Moderations.
    pub score_pct: u32,
    pub bot_authored: bool,
    pub warned_count: Option<u8>,
    pub should_kick: bool,
    /// Router điền nếu lưu counter thất bại.
    pub persist_error: Option<String>,
    /// Router điền nếu lưu dọn counter sau kick thất bại.
    pub cleanup_error: Option<String>,
}

/// Render thông báo nude — port phần notice trong khối `anti_nude` của JS.
pub fn render_nude_notice(
    data: &NudeNoticeData,
    delete: &DeleteReport,
    kick: &KickReport,
) -> (String, Vec<NoticeMention>) {
    let mut actions: Vec<String> = Vec::new();
    let delete_part = match &delete.first_error {
        Some(_) => "chưa thu hồi/xóa được ảnh".to_string(),
        None => {
            if data.bot_authored {
                "đã thu hồi ảnh thử nghiệm".to_string()
            } else {
                "đã xóa ảnh".to_string()
            }
        }
    };
    actions.push(delete_part);
    if data.bot_authored {
        actions.push("bỏ qua cảnh cáo và kick tài khoản bot khi tự kiểm tra".to_string());
    } else if let Some(pe) = &data.persist_error {
        actions.push("chưa lưu được lượt cảnh cáo nên chưa kick".to_string());
        let _ = pe;
    } else if data.should_kick {
        if kick.attempted && !kick.succeeded {
            actions.push(
                "đã đủ 3 lần cảnh cáo nhưng Zalo chưa cho kick; bot sẽ thử lại ở lần vi phạm tiếp theo"
                    .to_string(),
            );
        } else {
            actions.push("đã đủ 3 lần cảnh cáo và đã kick thành viên".to_string());
        }
    } else if let Some(n) = data.warned_count {
        actions.push(format!(
            "cảnh cáo lần {n}/{}; tái phạm tiếp theo sẽ bị kick",
            ANTI_NUDE_WARNING_LIMIT
        ));
    }
    let mut text = format!(
        "⛔ AI phát hiện ảnh vi phạm (điểm sexual {}%). {{member}}: {}.",
        data.score_pct,
        actions.join(", ")
    );
    if let Some(err) = &delete.first_error {
        text.push_str(&format!("\n⚠️ {err}"));
    }
    if let Some(pe) = &data.persist_error {
        text.push_str(&format!("\n⚠️ {pe}"));
    }
    if data.should_kick && kick.attempted && !kick.succeeded {
        if let Some(err) = &kick.error {
            text.push_str(&format!("\n⚠️ {err}"));
        }
    }
    if let Some(ce) = &data.cleanup_error {
        text.push_str(&format!("\n⚠️ {ce}"));
    }
    mention_message(&text, &data.member_name, &data.member_uid)
}

/// Dữ liệu để render thông báo anti-join (text thường, không mention).
#[derive(Debug, Clone)]
pub struct JoinNoticeData {
    pub member_name: String,
    /// Uid người vừa vào/ra — để thẻ vi phạm tag được người đó
    /// (2026-12-03: mọi notice vi phạm đều tag + JOHNTRAN).
    pub member_uid: String,
    pub warned_count: Option<u8>,
    pub should_kick: bool,
}

/// Render thông báo anti-join — port phần notice trong khối `group_event`.
pub fn render_join_notice(data: &JoinNoticeData, kick: &KickReport) -> String {
    if let Some(n) = data.warned_count {
        format!(
            "🚨 Anti-Join: {} đã tái tham gia nhóm nhiều lần trong 10 phút. Cảnh cáo lần {n}/3; lần tái phạm tiếp theo sẽ bị kick.",
            data.member_name
        )
    } else if data.should_kick {
        if kick.attempted && !kick.succeeded {
            let err = kick.error.clone().unwrap_or_default();
            format!(
                "⚠️ Anti-Join: đã đủ 3 lần cảnh cáo nhưng Zalo chưa cho kick thành viên. Bot sẽ thử lại khi thành viên tái tham gia: {err}"
            )
        } else {
            format!(
                "⛔ Anti-Join: {} đã vi phạm sau 3 lần cảnh cáo và bị kick khỏi nhóm.",
                data.member_name
            )
        }
    } else {
        String::new()
    }
}

/// Dữ liệu để render thông báo spam reaction.
#[derive(Debug, Clone)]
pub struct ReactionNoticeData {
    pub member_name: String,
    pub member_uid: String,
    pub warned_count: Option<u8>,
    pub should_kick: bool,
}

/// Render thông báo reaction — port phần notice trong khối `reaction`.
pub fn render_reaction_notice(
    data: &ReactionNoticeData,
    kick: &KickReport,
) -> (String, Vec<NoticeMention>) {
    let template = if let Some(n) = data.warned_count {
        format!(
            "🚨 {{member}}, phát hiện spam cảm xúc (hơn 5 reaction/10 giây). Cảnh cáo {n}/3; tái phạm lần 4 sẽ bị kick."
        )
    } else if data.should_kick {
        if kick.attempted && !kick.succeeded {
            let err = kick.error.clone().unwrap_or_default();
            format!(
                "⚠️ {{member}}, đã đủ 3 lần cảnh cáo Anti-Reaction nhưng chưa kick được: {err}"
            )
        } else {
            "⛔ {member}, đã tái phạm spam cảm xúc sau 3 lần cảnh cáo và bị kick khỏi nhóm.".to_string()
        }
    } else {
        String::new()
    };
    mention_message(&template, &data.member_name, &data.member_uid)
}

// ---------------------------------------------------------------------------
// Pipeline chính
// ---------------------------------------------------------------------------

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// Cắt chuỗi theo tối đa `max_units` đơn vị UTF-16 (JS `slice(0, 90)`).
fn truncate_utf16(text: &str, max_units: usize) -> String {
    if utf16_len(text) <= max_units {
        return text.to_string();
    }
    utf16_slice(text, 0, max_units).unwrap_or_else(|| text.to_string())
}

fn parse_video_params(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Object(_)) => value.unwrap().clone(),
        Some(Value::String(text)) => {
            serde_json::from_str(text).unwrap_or(Value::Object(Default::default()))
        }
        _ => Value::Object(Default::default()),
    }
}

enum MediaStage {
    Pass,
    Violate(PendingViolation),
    NeedQr(String),
}

enum NudeStage {
    Pass,
    NeedAi(PendingAiCheck),
    Stop,
}

struct Plan<'a> {
    observe_only: bool,
    event_type: AntiEventType,
    event: &'a Value,
    data: &'a Value,
    thread_id: String,
    user_id: String,
    user_name: String,
    is_self: bool,
    is_group: bool,
    flags: &'a AntiFlags,
    state: &'a mut AntiState,
    rates: &'a mut AntiRates,
    echo: &'a mut AntiSelfEcho,
    recall: &'a mut IntentionalRecall,
    bot_role: BotRole,
    bot_own_id: &'a str,
    allow_self_anti: bool,
    cached_undo: Option<&'a Value>,
    badwords: &'a [String],
    now_ms: u64,
    state_changed: bool,
    /// Lý do quét QR đã bỏ qua cho ảnh này (`qr-bot-chua-co-qtv` /
    /// `qr-khong-co-url-anh`) — để pipeline trả Ignore có lý do rõ
    /// thay vì `khong-vi-pham` chung chung (2026-12-03: user test
    /// antiqr không thấy báo gì, log không phân biệt được "ảnh không
    /// có QR" với "quét chưa từng chạy").
    qr_skip: Option<&'static str>,
}

impl<'a> Plan<'a> {
    fn from_input(input: AntiInput<'a>) -> Self {
        let AntiInput {
            event_type,
            event,
            is_group,
            flags,
            state,
            rates,
            echo,
            recall,
            bot_role,
            bot_own_id,
            allow_self_anti,
            cached_undo,
            badwords,
            now_ms,
        } = input;
        let data = event.get("data").unwrap_or(event);
        let mut user_id = v_str(data, "uidFrom")
            .or_else(|| v_str(data, "uid_from"))
            .unwrap_or("").to_string();
        if user_id.is_empty() && event_type == AntiEventType::Undo {
            user_id = cached_undo
                .and_then(|c| v_str(c, "uidFrom"))
                .unwrap_or("")
                .to_string();
        }
        let user_name = {
            let name = v_str(data, "dName").unwrap_or("");
            if !name.is_empty() {
                name.to_string()
            } else if event_type == AntiEventType::Undo {
                cached_undo
                    .and_then(|c| v_str(c, "dName"))
                    .unwrap_or("Bạn")
                    .to_string()
            } else {
                "Bạn".to_string()
            }
        };
        let is_self = event.get("isSelf").and_then(|v| v.as_bool()).unwrap_or(false);
        Self {
            observe_only: false,
            event_type,
            event,
            data,
            thread_id: v_str(event, "threadId")
                .or_else(|| v_str(event, "thread_id"))
                .or_else(|| v_str(data, "threadId"))
                .unwrap_or("").to_string(),
            user_id,
            user_name,
            is_self,
            is_group,
            flags,
            state,
            rates,
            echo,
            recall,
            bot_role,
            bot_own_id,
            allow_self_anti,
            cached_undo,
            badwords,
            now_ms,
            state_changed: false,
            qr_skip: None,
        }
    }

    fn ignore(&self, reason: &'static str) -> AntiOutcome {
        AntiOutcome::Ignore {
            reason,
            state_changed: self.state_changed,
        }
    }

    fn actions(&self, actions: Vec<AntiAction>) -> AntiOutcome {
        AntiOutcome::Actions {
            actions,
            state_changed: self.state_changed,
        }
    }

    fn violation(
        &self,
        warning_key: &str,
        reason: &str,
        delete_targets: Vec<MsgRef>,
    ) -> PendingViolation {
        PendingViolation {
            warning_key: warning_key.to_string(),
            reason: reason.to_string(),
            delete_targets,
            user_id: self.user_id.clone(),
            user_name: self.user_name.clone(),
        }
    }

    fn current_msg_ref(&self) -> MsgRef {
        MsgRef {
            cli_msg_id: v_str(self.data, "cliMsgId").unwrap_or("").to_string(),
            msg_id: v_str(self.data, "msgId").unwrap_or("").to_string(),
            uid_from: self.user_id.clone(),
        }
    }

    fn is_bot_authored(&self) -> bool {
        if self.is_self {
            return true;
        }
        !self.bot_own_id.is_empty() && self.bot_own_id == self.user_id
    }

    fn undo_cli_msg_id(&self) -> Option<String> {
        self.data
            .get("content")
            .and_then(|c| c.get("cliMsgId"))
            .or_else(|| self.data.get("cliMsgId"))
            .map(value_to_string)
            .filter(|s| !s.is_empty())
    }

    /// Có bỏ qua tin do bot gửi không — port `shouldSkipSelfEvent`.
    /// Zalo trả uidFrom="0" cho tin do chính acc bot gửi: chỉ bỏ qua
    /// cứng khi `allow_self_anti=false` (giống nhánh is_self bên dưới).
    /// Trước đây "0" bị bỏ qua cứng bất kể cấu hình — tin self gửi
    /// dạng frame đơn (uidFrom còn "0", chưa qua expand) không bao giờ
    /// bị anti kiểm tra dù config.toml đã bật `allow_self_anti=true`
    /// để tự kiểm thử, nên user test anti bằng chính acc bot thấy
    /// anti "không hoạt động".
    fn should_skip_self(&mut self) -> bool {
        if self.user_id == "0" && !self.allow_self_anti {
            return true;
        }
        if !self.is_self {
            return false;
        }
        if self.echo.is_echo(&self.thread_id, self.data, self.now_ms) {
            return true;
        }
        !self.allow_self_anti
    }

    fn run(&mut self) -> AntiOutcome {
        // 1. Thu hồi chủ động / tin do Anti tự gửi → bỏ qua (tránh vòng lặp).
        if self.event_type == AntiEventType::Undo {
            if let Some(cli) = self.undo_cli_msg_id() {
                if self.recall.is_intentional(&self.thread_id, &cli, self.now_ms) {
                    return self.ignore("thu-hoi-chu-dong");
                }
            }
            if let Some(cached) = self.cached_undo {
                if self.echo.is_cached_echo(&self.thread_id, cached, self.now_ms) {
                    return self.ignore("vong-lap-anti-recall");
                }
            }
        }
        // 2. Nhóm / thread / người gửi.
        if !self.is_group || self.thread_id.is_empty() {
            return self.ignore("khong-phai-nhom");
        }
        if self.user_id.is_empty()
            && self.event_type != AntiEventType::Undo
            && self.event_type != AntiEventType::GroupJoin
        {
            return self.ignore("thieu-uid-nguoi-gui");
        }
        if self.event_type == AntiEventType::Undo && self.user_id.is_empty() {
            return self.ignore("thu-hoi-khong-co-uid");
        }
        // 3. Tin do bot gửi (trừ sự kiện join khi bot là người mời).
        let is_join_event = self.event_type == AntiEventType::GroupJoin
            && v_str(self.event, "type").unwrap_or("").to_lowercase() == "join";
        if self.should_skip_self() && !is_join_event {
            return self.ignore("tin-do-bot-gui");
        }
        // 4. Không có cờ liên quan đang bật.
        if !self.flags.any_relevant(self.event_type) {
            return self.ignore("khong-co-co-bat");
        }
        match self.event_type {
            AntiEventType::GroupJoin => self.join_flow(),
            AntiEventType::Reaction => self.reaction_flow(),
            AntiEventType::Undo => self.undo_flow(),
            AntiEventType::Message => self.message_pipeline(),
        }
    }

    /// Thực thi một vi phạm đã phát hiện: xóa tin + đăng ký cảnh cáo/kick
    /// + notice — port `enforceAntiViolation`.
    fn enforce(&mut self, violation: PendingViolation) -> AntiOutcome {
        if self.observe_only {
            return AntiOutcome::Observed {
                rule: violation.warning_key.trim_end_matches("_warnings").to_owned(),
            };
        }
        if !self.bot_role.is_privileged() {
            return self.ignore("bot-chua-co-qtv");
        }
        let bot_authored = self.is_bot_authored();
        let targets = if violation.delete_targets.is_empty() {
            vec![self.current_msg_ref()]
        } else {
            violation.delete_targets.clone()
        };
        let mut actions: Vec<AntiAction> = Vec::new();
        for target in &targets {
            actions.push(AntiAction::DeleteMessage {
                thread_id: self.thread_id.clone(),
                target: target.clone(),
                bot_authored,
            });
        }
        if bot_authored {
            actions.push(AntiAction::SendViolationNotice {
                thread_id: self.thread_id.clone(),
                data: ViolationNoticeData {
                    member_name: violation.user_name.clone(),
                    member_uid: violation.user_id.clone(),
                    reason: violation.reason.clone(),
                    bot_authored: true,
                    warned_count: None,
                    should_kick: false,
                    persist_error: None,
                },
            });
            return self.actions(actions);
        }
        match register_violation(self.state, &violation.warning_key, &violation.user_id) {
            ViolationOutcome::Warned(n) => {
                self.state_changed = true;
                actions.push(AntiAction::SendViolationNotice {
                    thread_id: self.thread_id.clone(),
                    data: ViolationNoticeData {
                        member_name: violation.user_name.clone(),
                        member_uid: violation.user_id.clone(),
                        reason: violation.reason.clone(),
                        bot_authored: false,
                        warned_count: Some(n),
                        should_kick: false,
                        persist_error: None,
                    },
                });
            }
            ViolationOutcome::ShouldKick => {
                actions.push(AntiAction::KickMember {
                    thread_id: self.thread_id.clone(),
                    user_id: violation.user_id.clone(),
                });
                actions.push(AntiAction::ClearWarning {
                    warnings_key: violation.warning_key.clone(),
                    user_id: violation.user_id.clone(),
                });
                actions.push(AntiAction::SendViolationNotice {
                    thread_id: self.thread_id.clone(),
                    data: ViolationNoticeData {
                        member_name: violation.user_name.clone(),
                        member_uid: violation.user_id.clone(),
                        reason: violation.reason.clone(),
                        bot_authored: false,
                        warned_count: None,
                        should_kick: true,
                        persist_error: None,
                    },
                });
            }
        }
        self.actions(actions)
    }

    // -- message pipeline -------------------------------------------------

    fn message_pipeline(&mut self) -> AntiOutcome {
        let kind = get_message_kind(self.data);
        match self.stage_media(kind) {
            MediaStage::Pass => {}
            MediaStage::Violate(v) => return self.enforce(v),
            MediaStage::NeedQr(url) => {
                return AntiOutcome::NeedQrDecode(PendingQrDecode { image_url: url });
            }
        }
        if let Some(v) = self.stage_other_word() {
            return self.enforce(v);
        }
        match self.stage_nude(kind) {
            NudeStage::Pass => {}
            NudeStage::NeedAi(p) => return AntiOutcome::NeedAiCheck(p),
            NudeStage::Stop => return self.ignore("bot-chua-co-qtv"),
        }
        let outcome = self.run_url_stage(false);
        match outcome {
            // Ảnh đã qua hết pipeline mà không vi phạm: nếu quét QR đã
            // bị bỏ qua thì trả đúng lý do đó để log chẩn đoán được.
            AntiOutcome::Ignore {
                reason,
                state_changed,
            } if reason == "khong-vi-pham" => match self.qr_skip {
                Some(qr_reason) => AntiOutcome::Ignore {
                    reason: qr_reason,
                    state_changed,
                },
                None => AntiOutcome::Ignore {
                    reason,
                    state_changed,
                },
            },
            other => other,
        }
    }

    /// Tiếp tục pipeline sau khi biết ảnh KHÔNG chứa QR: từ payload lỗi.
    fn run_after_qr(&mut self) -> AntiOutcome {
        if let Some(v) = self.stage_other_word() {
            return self.enforce(v);
        }
        match self.stage_nude(get_message_kind(self.data)) {
            NudeStage::Pass => {}
            NudeStage::NeedAi(p) => return AntiOutcome::NeedAiCheck(p),
            NudeStage::Stop => return self.ignore("bot-chua-co-qtv"),
        }
        self.run_url_stage(false)
    }

    fn stage_media(&mut self, kind: Option<&str>) -> MediaStage {
        const MEDIA_RULES: [(&str, &str, &str); 8] = [
            ("anti_card", "card", "danh thiếp"),
            ("anti_doodle", "doodle", "nét vẽ doodle"),
            ("anti_file", "file", "tập tin đính kèm"),
            ("anti_gif", "gif", "ảnh động GIF"),
            ("anti_location", "location", "vị trí bản đồ"),
            ("anti_video", "video", "video clip"),
            ("anti_voice", "voice", "tin nhắn thoại"),
            ("anti_sticker", "sticker", "nhãn dán sticker"),
        ];
        let media_block = kind.and_then(|k| {
            MEDIA_RULES
                .iter()
                .find(|(flag, expected, _)| self.flags.get(flag) && *expected == k)
        });
        // QR trong ảnh thường: chỉ giải mã khi bot có QTV (JS gate bằng
        // ensureBotKey); không có QTV thì coi như không có QR.
        let should_scan_qr = self.flags.anti_qr && kind == Some("photo") && !self.flags.anti_photo;
        if should_scan_qr && !self.observe_only {
            if !self.bot_role.is_privileged() {
                // Ghi lý do để log phân biệt "chưa quét" với "ảnh sạch".
                self.qr_skip = Some("qr-bot-chua-co-qtv");
            } else if let Some(url) = get_image_url(self.data) {
                return MediaStage::NeedQr(url);
            } else {
                self.qr_skip = Some("qr-khong-co-url-anh");
            }
        }
        let qr_blocked = self.flags.anti_qr && kind == Some("qr");
        let photo_blocked = self.flags.anti_photo && matches!(kind, Some("photo") | Some("qr"));
        if let Some((flag, _, label)) = media_block {
            // GIF do chính acc bot gửi (vd GIF autosend theo giờ): miễn
            // trừ khỏi anti_gif — so sender uid với uid bot lúc login
            // (`is_bot_authored`, helper dùng chung với enforce()/nude).
            // Live 2026-11-28: echo Zalo trả về với uidFrom = uid thật
            // của bot, isSelf không bật (expand chỉ bật isSelf khi
            // uidFrom == "0") nên `should_skip_self` không chặn được,
            // anti_gif xóa mất GIF autosend. Chỉ miễn anti_gif: các
            // anti khác vẫn kiểm tra tin bot như cũ khi
            // `allow_self_anti=true` (tự kiểm thử anti).
            if *flag == "anti_gif" && self.is_bot_authored() {
                return MediaStage::Pass;
            }
            return MediaStage::Violate(self.violation(
                &format!("{flag}_warnings"),
                &format!("nhóm không cho phép gửi {label}."),
                Vec::new(),
            ));
        }
        if qr_blocked {
            return MediaStage::Violate(self.violation(
                "anti_qr_warnings",
                "nhóm không cho phép gửi mã QR.",
                Vec::new(),
            ));
        }
        if photo_blocked {
            return MediaStage::Violate(self.violation(
                "anti_photo_warnings",
                "nhóm không cho phép gửi hình ảnh.",
                Vec::new(),
            ));
        }
        MediaStage::Pass
    }

    fn stage_other_word(&mut self) -> Option<PendingViolation> {
        if self.flags.anti_other && is_malformed_payload(self.data) {
            return Some(self.violation(
                "anti_other_warnings",
                "payload lỗi hoặc không được Zalo hỗ trợ.",
                Vec::new(),
            ));
        }
        if self.flags.anti_taghide && has_hidden_mention(self.data) {
            return Some(self.violation(
                "anti_taghide_warnings",
                "không được dùng nhắc tên ẩn hoặc mention sai vị trí.",
                Vec::new(),
            ));
        }
        if self.flags.anti_word {
            if let Some(word) = find_bad_word(self.data, self.badwords) {
                return Some(self.violation(
                    "anti_word_warnings",
                    &format!("phát hiện từ ngữ bị cấm ({word})."),
                    Vec::new(),
                ));
            }
        }
        None
    }

    fn stage_nude(&mut self, kind: Option<&str>) -> NudeStage {
        if self.observe_only || !self.flags.anti_nude || !is_photo_message(self.data) {
            return NudeStage::Pass;
        }
        let Some(image_url) = get_image_url(self.data) else {
            return NudeStage::Pass;
        };
        // JS: không có QTV thì return khỏi handler (dừng toàn bộ pipeline).
        if !self.bot_role.is_privileged() {
            return NudeStage::Stop;
        }
        let _ = kind;
        let id_part = self
            .data
            .get("cliMsgId")
            .and_then(|v| v.as_str())
            .or_else(|| self.data.get("msgId").and_then(|v| v.as_str()))
            .unwrap_or(&image_url);
        let check_id = format!("{}:{id_part}", self.thread_id);
        if self.rates.nude_begin(&check_id) {
            NudeStage::NeedAi(PendingAiCheck { image_url, check_id })
        } else {
            // Đang có một lần kiểm tra khác chạy → bỏ qua như JS.
            NudeStage::Pass
        }
    }

    /// Giai đoạn URL + burst. `skip_danger_scan=true` khi đã quét xong ở
    /// [`apply_url_scan`] (đi thẳng tới anti_link).
    fn run_url_stage(&mut self, skip_danger_scan: bool) -> AntiOutcome {
        let urls = extract_message_urls(self.data);
        if !urls.is_empty() && self.flags.anti_danger_link && !skip_danger_scan {
            // JS: không có QTV thì return khỏi handler.
            if !self.observe_only && !self.bot_role.is_privileged() {
                return self.ignore("bot-chua-co-qtv");
            }
            let mut to_scan: Vec<String> = Vec::new();
            for url in &urls {
                if is_group_invite_url(url) {
                    if self.observe_only {
                        return AntiOutcome::Observed { rule: "anti_danger_link".into() };
                    }
                    let reason = format!(
                        "phát hiện link mời nhóm khác trên Zalo hoặc URL không an toàn ({}).",
                        truncate_utf16(url, 90)
                    );
                    return self.enforce(self.violation("anti_link_warnings", &reason, Vec::new()));
                }
                if self.observe_only {
                    continue;
                }
                match self.rates.url_scan_cached(url, self.now_ms) {
                    Some(true) => {
                        let reason = format!(
                            "phát hiện link mời nhóm khác trên Zalo hoặc URL không an toàn ({}).",
                            truncate_utf16(url, 90)
                        );
                        return self
                            .enforce(self.violation("anti_link_warnings", &reason, Vec::new()));
                    }
                    Some(false) => {}
                    None => to_scan.push(url.clone()),
                }
            }
            if !to_scan.is_empty() {
                return AntiOutcome::NeedUrlScan(PendingUrlScan { urls: to_scan });
            }
            // Tất cả URL đã cache an toàn → rơi xuống kiểm tra anti_link.
        }
        if !urls.is_empty() && self.flags.anti_link {
            return self.enforce(self.violation(
                "anti_link_warnings",
                "không được gửi link trong nhóm này.",
                Vec::new(),
            ));
        }
        self.run_burst_stage()
    }

    fn run_burst_stage(&mut self) -> AntiOutcome {
        // Spam sticker: hơn 5 sticker / 4 giây.
        if self.flags.anti_sticker_spam && is_sticker_message(self.data) {
            let target = match (
                v_str(self.data, "cliMsgId"),
                v_str(self.data, "msgId"),
            ) {
                (Some(cli), Some(msg)) => Some(MsgRef {
                    cli_msg_id: cli.to_string(),
                    msg_id: msg.to_string(),
                    uid_from: self.user_id.clone(),
                }),
                _ => None,
            };
            if let Some(targets) =
                self.rates
                    .record_sticker(&self.thread_id, &self.user_id, self.now_ms, target)
            {
                return self.enforce(self.violation(
                    "anti_sticker_spam_warnings",
                    "không được dội bom sticker (hơn 5 sticker trong 4 giây).",
                    targets,
                ));
            }
        }
        // Spam tin nhắn chữ: hơn 5 tin / 5 giây (chỉ tính tin text).
        if self.flags.anti_spam && get_message_kind(self.data) == Some("text") {
            let target = self.current_msg_ref();
            if let Some(targets) =
                self.rates
                    .record_spam(&self.thread_id, &self.user_id, self.now_ms, target)
            {
                let delete_targets = if targets.is_empty() {
                    vec![self.current_msg_ref()]
                } else {
                    targets
                };
                return self.enforce(self.violation(
                    "anti_spam_warnings",
                    "vui lòng không spam: gửi tin nhắn quá dồn dập (hơn 5 tin trong 5 giây).",
                    delete_targets,
                ));
            }
        }
        self.ignore("khong-vi-pham")
    }

    // -- group_event (join) ------------------------------------------------

    fn join_flow(&mut self) -> AntiOutcome {
        let members: Vec<(String, String)> = self
            .data
            .get("updateMembers")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|m| {
                        let id = v_str(m, "id").unwrap_or("").to_string();
                        let name = v_str(m, "dName")
                            .or_else(|| v_str(m, "name"))
                            .unwrap_or("")
                            .to_string();
                        (id, name)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if members.is_empty() {
            return self.ignore("join-khong-co-thanh-vien");
        }
        if !self.bot_role.is_privileged() {
            return self.ignore("bot-chua-co-qtv");
        }
        let mut actions: Vec<AntiAction> = Vec::new();
        for (uid, name) in members {
            if uid.is_empty() || (!self.bot_own_id.is_empty() && uid == self.bot_own_id) {
                continue;
            }
            let display = if name.is_empty() { uid.clone() } else { name };
            let history_len = {
                let history = self.state.join_history.entry(uid.clone()).or_default();
                history.retain(|t| self.now_ms.saturating_sub(*t) <= ANTI_JOIN_WINDOW_MS);
                history.push(self.now_ms);
                history.len()
            };
            if history_len == 1 {
                // Lần vào đầu tiên: lập mốc, xóa cảnh cáo cũ (nếu có).
                self.state.join_warnings.remove(&uid);
                self.state_changed = true;
                continue;
            }
            let current = self
                .state
                .join_warnings
                .get(&uid)
                .copied()
                .unwrap_or(0)
                .min(ANTI_NUDE_WARNING_LIMIT);
            if current < ANTI_NUDE_WARNING_LIMIT {
                let next = current + 1;
                self.state.join_warnings.insert(uid.clone(), next);
                if let Some(history) = self.state.join_history.get_mut(&uid) {
                    let len = history.len();
                    if len > 10 {
                        history.drain(..len - 10);
                    }
                }
                self.state_changed = true;
                actions.push(AntiAction::SendJoinNotice {
                    thread_id: self.thread_id.clone(),
                    data: JoinNoticeData {
                        member_name: display,
                        member_uid: uid.clone(),
                        warned_count: Some(next),
                        should_kick: false,
                    },
                });
            } else {
                if let Some(history) = self.state.join_history.get_mut(&uid) {
                    let len = history.len();
                    if len > 10 {
                        history.drain(..len - 10);
                    }
                }
                self.state
                    .join_warnings
                    .insert(uid.clone(), ANTI_NUDE_WARNING_LIMIT);
                self.state_changed = true;
                actions.push(AntiAction::KickMember {
                    thread_id: self.thread_id.clone(),
                    user_id: uid.clone(),
                });
                actions.push(AntiAction::ClearJoinRecord { user_id: uid.clone() });
                actions.push(AntiAction::SendJoinNotice {
                    thread_id: self.thread_id.clone(),
                    data: JoinNoticeData {
                        member_name: display,
                        member_uid: uid.clone(),
                        warned_count: None,
                        should_kick: true,
                    },
                });
            }
        }
        if actions.is_empty() {
            return self.ignore("join-lan-dau");
        }
        self.actions(actions)
    }

    // -- reaction -----------------------------------------------------------

    fn reaction_flow(&mut self) -> AntiOutcome {
        let count = self
            .rates
            .record_reaction(&self.thread_id, &self.user_id, self.now_ms);
        if count <= ANTI_REACTION_LIMIT {
            return self.ignore("reaction-duoi-nguong");
        }
        self.rates.clear_reaction(&self.thread_id, &self.user_id);
        if !self.bot_role.is_privileged() {
            return self.ignore("bot-chua-co-qtv");
        }
        match register_violation(self.state, "anti_reaction_warnings", &self.user_id) {
            ViolationOutcome::Warned(n) => {
                self.state_changed = true;
                self.actions(vec![AntiAction::SendReactionNotice {
                    thread_id: self.thread_id.clone(),
                    data: ReactionNoticeData {
                        member_name: self.user_name.clone(),
                        member_uid: self.user_id.clone(),
                        warned_count: Some(n),
                        should_kick: false,
                    },
                }])
            }
            ViolationOutcome::ShouldKick => self.actions(vec![
                AntiAction::KickMember {
                    thread_id: self.thread_id.clone(),
                    user_id: self.user_id.clone(),
                },
                AntiAction::ClearWarning {
                    warnings_key: "anti_reaction_warnings".to_string(),
                    user_id: self.user_id.clone(),
                },
                AntiAction::SendReactionNotice {
                    thread_id: self.thread_id.clone(),
                    data: ReactionNoticeData {
                        member_name: self.user_name.clone(),
                        member_uid: self.user_id.clone(),
                        warned_count: None,
                        should_kick: true,
                    },
                },
            ]),
        }
    }

    // -- undo (anti-recall) -------------------------------------------------

    fn undo_flow(&mut self) -> AntiOutcome {
        let Some(cached) = self.cached_undo else {
            return self.ignore("undo-khong-tim-thay-cache");
        };
        if let Some(cached_thread) = cached.get("threadId").and_then(|v| v.as_str()) {
            if cached_thread != self.thread_id {
                return self.ignore("undo-sai-nhom");
            }
        }
        if !self.bot_role.is_privileged() {
            return self.ignore("bot-chua-co-qtv");
        }
        let time_send = cached
            .get("timestamp")
            .and_then(|v| v.as_u64())
            .or_else(|| cached.get("ts").and_then(|v| v.as_u64()))
            .unwrap_or(self.now_ms);
        let time_undo = self
            .data
            .get("ts")
            .and_then(|v| v.as_u64())
            .unwrap_or(self.now_ms);
        let msg_type = v_str(cached, "msgType").unwrap_or("");
        let content = cached.get("content").cloned().unwrap_or(Value::Null);
        let mut actions: Vec<AntiAction> = Vec::new();
        match msg_type {
            "chat.photo" | "chat.image" => {
                let title = v_str(&content, "title").unwrap_or("");
                let text = format_undo_message(&self.user_name, time_send, time_undo, title);
                // URL ảnh Zalo không chỉ ở `href` (xem `get_image_url`):
                // ảnh photoUrl/oriUrl/normalUrl/attach trước đây rơi về
                // text-only, mất ảnh khôi phục.
                match image_url_from_content(&content) {
                    Some(url) => actions.push(AntiAction::SendRestorePhoto {
                        thread_id: self.thread_id.clone(),
                        text,
                        image_url: url,
                    }),
                    None => actions.push(AntiAction::SendRestoreText {
                        thread_id: self.thread_id.clone(),
                        text,
                    }),
                }
            }
            "chat.video.msg" => {
                let text = format_undo_message(&self.user_name, time_send, time_undo, "");
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text,
                });
                if let Some(href) = v_str(&content, "href") {
                    let params = parse_video_params(content.get("params"));
                    actions.push(AntiAction::SendRestoreVideo {
                        thread_id: self.thread_id.clone(),
                        video_url: href.to_string(),
                        thumbnail_url: v_str(&content, "thumb").map(|s| s.to_string()),
                        duration: params
                            .get("duration")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32,
                        width: params
                            .get("video_width")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32,
                        height: params
                            .get("video_height")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32,
                    });
                }
            }
            "chat.sticker" => {
                let text = format_undo_message(&self.user_name, time_send, time_undo, "");
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text,
                });
                let cate_id = content
                    .get("catId")
                    .or_else(|| content.get("cateId"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let sticker_type = content.get("type").and_then(|v| v.as_i64()).unwrap_or(0);
                actions.push(AntiAction::SendRestoreSticker {
                    thread_id: self.thread_id.clone(),
                    sticker_id: content
                        .get("id")
                        .map(value_to_string)
                        .unwrap_or_default(),
                    cate_id,
                    sticker_type,
                });
            }
            "chat.voice" => {
                let text = format_undo_message(&self.user_name, time_send, time_undo, "");
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text,
                });
                if let Some(href) = v_str(&content, "href") {
                    actions.push(AntiAction::SendRestoreVoice {
                        thread_id: self.thread_id.clone(),
                        voice_url: href.to_string(),
                    });
                }
            }
            "chat.recommended" => {
                let action = v_str(&content, "action").unwrap_or("");
                let href = v_str(&content, "href").unwrap_or("");
                if action == "recommended.link" {
                    let title = v_str(&content, "title")
                        .unwrap_or("")
                        .replace(href, "")
                        .trim()
                        .to_string();
                    let text = format_undo_message(&self.user_name, time_send, time_undo, &title);
                    actions.push(AntiAction::SendRestoreLink {
                        thread_id: self.thread_id.clone(),
                        text,
                        link: href.to_string(),
                    });
                } else if action == "recommended.user" {
                    let text = format_undo_message(&self.user_name, time_send, time_undo, "");
                    actions.push(AntiAction::SendRestoreText {
                        thread_id: self.thread_id.clone(),
                        text,
                    });
                    let user_id = content.get("params").map(value_to_string).unwrap_or_default();
                    actions.push(AntiAction::SendRestoreCard {
                        thread_id: self.thread_id.clone(),
                        user_id,
                    });
                }
            }
            "chat.gif" | "share.file" => {
                let Some(href) = v_str(&content, "href") else {
                    return self.ignore("undo-file-khong-co-link");
                };
                let title = v_str(&content, "title").unwrap_or("");
                let text = format_undo_message(&self.user_name, time_send, time_undo, title);
                // Như video/sticker/voice: gửi text giải thích TRƯỚC rồi
                // mới gửi file — trước đây chỉ đẩy SendRestoreFile mà
                // executor lại bỏ qua `text` của nó, nên nhóm thấy file
                // hiện lại mà không biết ai thu hồi/lúc nào.
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text: text.clone(),
                });
                actions.push(AntiAction::SendRestoreFile {
                    thread_id: self.thread_id.clone(),
                    text,
                    file_url: href.to_string(),
                    file_name_hint: format!("anti_undo_{}.dat", self.now_ms),
                });
            }
            "webchat" => {
                let text_content = match &content {
                    Value::String(text) => text.clone(),
                    _ => v_str(&content, "title").unwrap_or("").to_string(),
                };
                let text = format_undo_message(&self.user_name, time_send, time_undo, &text_content);
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text,
                });
            }
            _ => {
                let text_content = match &content {
                    Value::String(text) => text.clone(),
                    _ => v_str(&content, "title").unwrap_or("").to_string(),
                };
                if text_content.is_empty() {
                    return self.ignore("undo-khong-co-noi-dung");
                }
                let text = format_undo_message(&self.user_name, time_send, time_undo, &text_content);
                actions.push(AntiAction::SendRestoreText {
                    thread_id: self.thread_id.clone(),
                    text,
                });
            }
        }
        if actions.is_empty() {
            return self.ignore("undo-khong-co-noi-dung");
        }
        // Ghi lịch sử thu hồi TRƯỚC các bước gửi khôi phục: chỉ tới được
        // đây khi anti thật sự khôi phục (các nhánh Ignore ở trên đã
        // return), và bản ghi không phụ thuộc việc gửi sau đó có lỗi không.
        if let Some(msg) = RecalledMessage::from_cached(cached, self.now_ms) {
            actions.insert(0, AntiAction::RecordRecall { msg });
        }
        self.actions(actions)
    }
}

// ---------------------------------------------------------------------------
// Entry points công khai
// ---------------------------------------------------------------------------

/// Chạy pipeline Anti cho một sự kiện — port `handleAntiEvent`.
/// Router chỉ gọi khi [`AntiFlags::any_relevant`] là `true` (fast path),
/// và đã resolve `bot_role` (cache theo nhóm).
pub fn plan_anti_event(input: AntiInput<'_>) -> AntiOutcome {
    let mut plan = Plan::from_input(input);
    plan.run()
}

/// Only burst windows survive between messages. The caller can receive a rule
/// name, never a moderation action, notice, URL, or message body.
pub struct MessageObserver {
    rates: AntiRates,
    badwords: Vec<String>,
}

impl MessageObserver {
    pub fn new(badwords: Vec<String>) -> Self {
        Self { rates: AntiRates::default(), badwords }
    }

    /// Thay toàn bộ danh sách từ cấm đang chạy (dùng sau `/add word` để
    /// khỏi restart bot — router khóa observer rồi gọi hàm này với danh
    /// sách gộp mới từ `extra_words::merged_badwords`).
    pub fn set_badwords(&mut self, words: Vec<String>) {
        self.badwords = words;
    }

    pub fn observe(
        &mut self, event: &Value, flags: &AntiFlags,
        bot_id: &str, allow_self: bool, now_ms: u64,
    ) -> Option<String> {
        let mut state = AntiState::default();
        let mut echo = AntiSelfEcho::default();
        let mut recall = IntentionalRecall::default();
        let mut plan = Plan::from_input(AntiInput {
            event_type: AntiEventType::Message, event, is_group: true, flags,
            state: &mut state, rates: &mut self.rates, echo: &mut echo, recall: &mut recall,
            bot_role: BotRole::Unknown, bot_own_id: bot_id, allow_self_anti: allow_self,
            cached_undo: None, badwords: &self.badwords, now_ms,
        });
        plan.observe_only = true;
        plan.is_self = plan.is_bot_authored();
        match plan.run() {
            AntiOutcome::Observed { rule } => Some(rule),
            _ => None,
        }
    }
}

/// Tiếp tục sau khi quét URL xong. `unsafe_url`: URL đầu tiên không an
/// toàn (link mời nhóm / `scanURL` trả `isSafe=false`), hoặc `None` nếu
/// tất cả an toàn → đi tiếp kiểm tra anti_link rồi spam.
pub fn apply_url_scan(
    input: AntiInput<'_>,
    _pending: PendingUrlScan,
    unsafe_url: Option<String>,
) -> AntiOutcome {
    let mut plan = Plan::from_input(input);
    if let Some(url) = unsafe_url {
        let reason = format!(
            "phát hiện link mời nhóm khác trên Zalo hoặc URL không an toàn ({}).",
            truncate_utf16(&url, 90)
        );
        let violation = plan.violation("anti_link_warnings", &reason, Vec::new());
        return plan.enforce(violation);
    }
    plan.run_url_stage(true)
}

/// Tiếp tục sau khi kiểm duyệt ảnh AI xong. `explicit=true` nghĩa là ảnh
/// 18+ (điểm sexual ≥ ngưỡng). AI lỗi → gọi với `explicit=false` để đi
/// tiếp như JS (catch rồi rơi xuống kiểm tra URL).
pub fn apply_ai_verdict(
    input: AntiInput<'_>,
    pending: PendingAiCheck,
    explicit: bool,
    score: f64,
) -> AntiOutcome {
    let mut plan = Plan::from_input(input);
    plan.rates.nude_end(&pending.check_id);
    if !explicit {
        return plan.run_url_stage(false);
    }
    if !plan.bot_role.is_privileged() {
        return plan.ignore("bot-chua-co-qtv");
    }
    let bot_authored = plan.is_bot_authored();
    let score_pct = (score * 100.0).round() as u32;
    let mut actions = vec![AntiAction::DeleteMessage {
        thread_id: plan.thread_id.clone(),
        target: plan.current_msg_ref(),
        bot_authored,
    }];
    if bot_authored {
        actions.push(AntiAction::SendNudeNotice {
            thread_id: plan.thread_id.clone(),
            data: NudeNoticeData {
                member_name: plan.user_name.clone(),
                member_uid: plan.user_id.clone(),
                score_pct,
                bot_authored: true,
                warned_count: None,
                should_kick: false,
                persist_error: None,
                cleanup_error: None,
            },
        });
        return plan.actions(actions);
    }
    match register_violation(plan.state, "anti_nude_warnings", &plan.user_id) {
        ViolationOutcome::Warned(n) => {
            plan.state_changed = true;
            actions.push(AntiAction::SendNudeNotice {
                thread_id: plan.thread_id.clone(),
                data: NudeNoticeData {
                    member_name: plan.user_name.clone(),
                    member_uid: plan.user_id.clone(),
                    score_pct,
                    bot_authored: false,
                    warned_count: Some(n),
                    should_kick: false,
                    persist_error: None,
                    cleanup_error: None,
                },
            });
        }
        ViolationOutcome::ShouldKick => {
            actions.push(AntiAction::KickMember {
                thread_id: plan.thread_id.clone(),
                user_id: plan.user_id.clone(),
            });
            actions.push(AntiAction::ClearWarning {
                warnings_key: "anti_nude_warnings".to_string(),
                user_id: plan.user_id.clone(),
            });
            actions.push(AntiAction::SendNudeNotice {
                thread_id: plan.thread_id.clone(),
                data: NudeNoticeData {
                    member_name: plan.user_name.clone(),
                    member_uid: plan.user_id.clone(),
                    score_pct,
                    bot_authored: false,
                    warned_count: None,
                    should_kick: true,
                    persist_error: None,
                    cleanup_error: None,
                },
            });
        }
    }
    plan.actions(actions)
}

/// Tiếp tục sau khi giải mã QR trong ảnh xong. `qr_found=true` → chặn
/// theo anti_qr; `false` → đi tiếp từ payload lỗi / từ cấm / AI nude.
pub fn apply_qr_verdict(
    input: AntiInput<'_>,
    _pending: PendingQrDecode,
    qr_found: bool,
) -> AntiOutcome {
    let mut plan = Plan::from_input(input);
    if qr_found {
        let violation = plan.violation(
            "anti_qr_warnings",
            "nhóm không cho phép gửi mã QR.",
            Vec::new(),
        );
        return plan.enforce(violation);
    }
    plan.run_after_qr()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Harness {
        flags: AntiFlags,
        state: AntiState,
        rates: AntiRates,
        echo: AntiSelfEcho,
        recall: IntentionalRecall,
        bot_role: BotRole,
        bot_own_id: String,
        allow_self_anti: bool,
        badwords: Vec<String>,
        now_ms: u64,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                flags: AntiFlags::default(),
                state: AntiState::default(),
                rates: AntiRates::default(),
                echo: AntiSelfEcho::default(),
                recall: IntentionalRecall::default(),
                bot_role: BotRole::Owner,
                bot_own_id: "BOT1".to_string(),
                allow_self_anti: false,
                badwords: default_badwords(),
                now_ms: 1_700_000_000_000,
            }
        }

        fn plan(&mut self, event_type: AntiEventType, event: &Value) -> AntiOutcome {
            self.plan_cached(event_type, event, None)
        }

        fn plan_cached(
            &mut self,
            event_type: AntiEventType,
            event: &Value,
            cached_undo: Option<&Value>,
        ) -> AntiOutcome {
            plan_anti_event(AntiInput {
                event_type,
                event,
                is_group: true,
                flags: &self.flags,
                state: &mut self.state,
                rates: &mut self.rates,
                echo: &mut self.echo,
                recall: &mut self.recall,
                bot_role: self.bot_role,
                bot_own_id: &self.bot_own_id,
                allow_self_anti: self.allow_self_anti,
                cached_undo,
                badwords: &self.badwords,
                now_ms: self.now_ms,
            })
        }

        fn plan_with(
            &mut self,
            event_type: AntiEventType,
            event: &Value,
            cached_undo: Option<&Value>,
            pending_url: Option<PendingUrlScan>,
            unsafe_url: Option<String>,
        ) -> AntiOutcome {
            match pending_url {
                Some(p) => apply_url_scan(
                    AntiInput {
                        event_type,
                        event,
                        is_group: true,
                        flags: &self.flags,
                        state: &mut self.state,
                        rates: &mut self.rates,
                        echo: &mut self.echo,
                        recall: &mut self.recall,
                        bot_role: self.bot_role,
                        bot_own_id: &self.bot_own_id,
                        allow_self_anti: self.allow_self_anti,
                        cached_undo,
                        badwords: &self.badwords,
                        now_ms: self.now_ms,
                    },
                    p,
                    unsafe_url,
                ),
                None => self.plan_cached(event_type, event, cached_undo),
            }
        }
    }

    fn ev_text(title: &str) -> Value {
        json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.text", "content": {"title": title}, "cliMsgId": "c1", "msgId": "m1"}})
    }

    fn ev_photo() -> Value {
        json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.photo", "content": {"title": "", "href": "https://example.com/a.jpg", "thumb": "https://example.com/t.jpg"}, "cliMsgId": "c1", "msgId": "m1"}})
    }

    #[test]
    fn observer_reports_local_matches_without_external_checks() {
        let mut observer = MessageObserver::new(default_badwords());
        let mut flags = AntiFlags {
            anti_qr: true, anti_nude: true, anti_danger_link: true, ..Default::default()
        };
        assert_eq!(observer.observe(&ev_photo(), &flags, "bot", false, 1), None);
        flags.anti_link = true;
        let link = json!({"thread_id":"G1","uid_from":"U1","content":"https://example.org"});
        assert_eq!(observer.observe(&link, &flags, "bot", false, 2).as_deref(), Some("anti_link"));
        assert_eq!(observer.observe(&link, &flags, "U1", false, 3), None);
        assert_eq!(observer.observe(&link, &flags, "U1", true, 4).as_deref(), Some("anti_link"));
        let invite = ev_text("https://zalo.me/g/abcd");
        assert_eq!(observer.observe(&invite, &flags, "bot", false, 5).as_deref(), Some("anti_danger_link"));
        flags.anti_photo = true;
        assert_eq!(observer.observe(&ev_photo(), &flags, "bot", false, 6).as_deref(), Some("anti_photo"));
        assert_eq!(observer.observe(&ev_text("xin chào"), &flags, "bot", false, 7), None);
    }

    #[test]
    fn observer_burst_is_scoped_to_group() {
        let flags = AntiFlags { anti_spam: true, ..Default::default() };
        let mut observer = MessageObserver::new(vec![]);
        let first = ev_text("hello");
        for ms in 0..ANTI_SPAM_LIMIT {
            assert!(observer.observe(&first, &flags, "bot", false, ms as u64).is_none());
        }
        let mut second = first.clone();
        second["threadId"] = json!("G2");
        assert!(observer.observe(&second, &flags, "bot", false, 100).is_none());
        assert_eq!(observer.observe(&first, &flags, "bot", false, 101).as_deref(), Some("anti_spam"));
    }

    fn ev_kind(msg_type: &str, content: Value) -> Value {
        json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": msg_type, "content": content, "cliMsgId": "c1", "msgId": "m1"}})
    }

    fn ev_join(uid: &str) -> Value {
        json!({"threadId": "G1", "type": "join", "data": {"updateMembers": [{"id": uid, "dName": "Moi"}]}})
    }

    fn ev_reaction() -> Value {
        json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An"}})
    }

    fn ev_undo() -> Value {
        json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "content": {"cliMsgId": "c1"}}})
    }

    fn cached_text() -> Value {
        json!({"threadId": "G1", "uidFrom": "U1", "dName": "An", "msgType": "chat.text", "content": {"title": "hello world"}, "timestamp": 1700000000000i64})
    }

    fn actions_of(outcome: &AntiOutcome) -> Option<&Vec<AntiAction>> {
        match outcome {
            AntiOutcome::Actions { actions, .. } => Some(actions),
            _ => None,
        }
    }

    fn is_ignore(outcome: &AntiOutcome) -> bool {
        matches!(outcome, AntiOutcome::Ignore { .. })
    }

    fn has_delete(actions: &[AntiAction]) -> bool {
        actions
            .iter()
            .any(|a| matches!(a, AntiAction::DeleteMessage { .. }))
    }

    fn has_kick(actions: &[AntiAction]) -> bool {
        actions
            .iter()
            .any(|a| matches!(a, AntiAction::KickMember { .. }))
    }

    fn has_violation_notice(actions: &[AntiAction]) -> bool {
        actions
            .iter()
            .any(|a| matches!(a, AntiAction::SendViolationNotice { .. }))
    }

    // -- cờ tắt / loại tin sai ---------------------------------------------

    #[test]
    fn tat_ca_co_tat_khong_chan() {
        let mut h = Harness::new();
        let out = h.plan(AntiEventType::Message, &ev_text("xem https://example.com"));
        assert!(is_ignore(&out), "co tat thi khong chan: {out:?}");
    }

    #[test]
    fn anti_link_chan_link_khong_chan_tin_thuong() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        let out = h.plan(AntiEventType::Message, &ev_text("xem https://example.com"));
        let actions = actions_of(&out).expect("phai chan link");
        assert!(has_delete(actions));
        assert!(has_violation_notice(actions));
        let out2 = h.plan(AntiEventType::Message, &ev_text("chao ca nha"));
        assert!(is_ignore(&out2), "tin thuong khong bi chan: {out2:?}");
    }

    #[test]
    fn anti_photo_chan_anh_khong_chan_chu() {
        let mut h = Harness::new();
        h.flags.anti_photo = true;
        let out = h.plan(AntiEventType::Message, &ev_photo());
        assert!(has_delete(actions_of(&out).expect("phai chan anh")));
        let out2 = h.plan(AntiEventType::Message, &ev_text("chao"));
        assert!(is_ignore(&out2));
    }

    #[test]
    fn anti_media_tung_loai() {
        let cases: [(&str, &str, Value, &str); 8] = [
            ("anti_card", "card", ev_kind("chat.recommended", json!({"action": "recommended.user", "params": "U5"})), "danh thiep"),
            ("anti_doodle", "doodle", ev_kind("chat.doodle", json!({})), "doodle"),
            ("anti_file", "file", ev_kind("share.file", json!({"href": "https://x/f.zip"})), "file"),
            ("anti_gif", "gif", ev_kind("chat.gif", json!({"href": "https://x/g.gif"})), "gif"),
            ("anti_location", "location", ev_kind("chat.location", json!({"lat": 1.0, "lng": 2.0})), "location"),
            ("anti_video", "video", ev_kind("chat.video.msg", json!({"href": "https://x/v.mp4"})), "video"),
            ("anti_voice", "voice", ev_kind("chat.voice", json!({"href": "https://x/v.mp3"})), "voice"),
            ("anti_sticker", "sticker", ev_kind("chat.sticker", json!({"id": "7", "catId": 1, "type": 1})), "sticker"),
        ];
        for (flag, kind, event, label) in cases {
            let mut h = Harness::new();
            h.flags.set(flag, true);
            let out = h.plan(AntiEventType::Message, &event);
            let actions = actions_of(&out)
                .unwrap_or_else(|| panic!("co {flag} phai chan {kind} ({label})"));
            assert!(has_delete(actions), "co {flag} phai xoa {kind}");
            // Sai loai khong chan: tin chu voi co media bat.
            let out2 = h.plan(AntiEventType::Message, &ev_text("chao"));
            assert!(is_ignore(&out2), "co {flag} khong chan tin chu: {out2:?}");
        }
    }

    #[test]
    fn anti_gif_khong_xoa_gif_do_bot_gui() {
        // Hồi quy live 2026-11-28 19:02 + 20:44: GIF autosend của chính
        // bot bị anti_gif xóa. Echo Zalo trả về với uidFrom = uid thật
        // của bot, isSelf không bật (expand chỉ bật isSelf khi
        // uidFrom == "0") nên `should_skip_self` không chặn được.
        // allow_self_anti=true = mặc định config: tin bot vẫn qua anti.
        let gif = |uid: &str, is_self: bool| {
            json!({"threadId": "G1", "isSelf": is_self, "data": {"uidFrom": uid, "dName": "Bot", "msgType": "chat.gif", "content": {"href": "https://x/g.gif"}, "cliMsgId": "c1", "msgId": "m1"}})
        };
        let mut h = Harness::new();
        h.flags.anti_gif = true;
        h.allow_self_anti = true;
        // GIF do bot gửi, uid thật, isSelf=false (dạng echo autosend).
        let out = h.plan(AntiEventType::Message, &gif("BOT1", false));
        assert!(is_ignore(&out), "gif do bot gui (uid that) khong bi xoa: {out:?}");
        // GIF do bot gửi, dạng isSelf=true.
        let out = h.plan(AntiEventType::Message, &gif("BOT1", true));
        assert!(is_ignore(&out), "gif do bot gui (isSelf) khong bi xoa: {out:?}");
        // GIF do người khác gửi vẫn bị xóa theo luật cũ.
        let out = h.plan(AntiEventType::Message, &gif("U1", false));
        assert!(
            has_delete(actions_of(&out).expect("gif nguoi khac phai bi xoa")),
            "gif nguoi khac phai bi xoa: {out:?}"
        );
        // Miễn trừ chỉ cho gif: ảnh do bot gửi vẫn bị anti_photo xóa.
        let mut h2 = Harness::new();
        h2.flags.anti_photo = true;
        h2.allow_self_anti = true;
        let photo = json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "BOT1", "dName": "Bot", "msgType": "chat.photo", "content": {"href": "https://x/p.jpg"}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h2.plan(AntiEventType::Message, &photo);
        assert!(
            has_delete(actions_of(&out).expect("anh do bot gui van bi anti_photo xoa")),
            "anh do bot gui van bi anti_photo xoa: {out:?}"
        );
    }

    #[test]
    fn anti_word_chan_tu_cam_khong_chan_tu_sach() {
        let mut h = Harness::new();
        h.flags.anti_word = true;
        let out = h.plan(AntiEventType::Message, &ev_text("mày đĩ quá"));
        assert!(has_delete(actions_of(&out).expect("phai chan tu cam")));
        let out2 = h.plan(AntiEventType::Message, &ev_text("chao ca nha"));
        assert!(is_ignore(&out2));
        // Dạng viết khác vẫn bắt (đĩ → đĩ, "di" không bắt vì giữ dấu).
        let out3 = h.plan(AntiEventType::Message, &ev_text("đi chơi đi"));
        assert!(is_ignore(&out3), "di khong dau khong phai tu cam: {out3:?}");
    }

    #[test]
    fn anti_taghide_chan_mention_an() {
        let mut h = Harness::new();
        h.flags.anti_taghide = true;
        // Mention ẩn: pos/len vượt quá độ dài tin.
        let event = json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.text", "content": {"title": "hi", "mentions": [{"uid": "U9", "pos": 10, "len": 5}]}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h.plan(AntiEventType::Message, &event);
        assert!(has_delete(actions_of(&out).expect("phai chan mention an")));
        // Mention đúng vị trí thì không chặn.
        let event2 = json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.text", "content": {"title": "@An hi", "mentions": [{"uid": "U9", "pos": 0, "len": 3}]}, "cliMsgId": "c1", "msgId": "m1"}});
        let out2 = h.plan(AntiEventType::Message, &event2);
        assert!(is_ignore(&out2));
    }

    #[test]
    fn anti_other_chan_payload_loi() {
        let mut h = Harness::new();
        h.flags.anti_other = true;
        let event = ev_kind("chat.unknown_thing", json!({"weird": true}));
        let out = h.plan(AntiEventType::Message, &event);
        assert!(has_delete(actions_of(&out).expect("phai chan payload lo")));
    }

    // -- QTV / bot-authored / cảnh cáo --------------------------------------

    #[test]
    fn bot_khong_qtv_khong_xoa() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        h.bot_role = BotRole::Member;
        let out = h.plan(AntiEventType::Message, &ev_text("xem https://example.com"));
        assert!(is_ignore(&out), "bot khong QTV thi khong xoa: {out:?}");
    }

    #[test]
    fn bot_authored_chi_xoa_khong_canh_cao() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        // allow_self_anti=true: tin bot tu gui cung bi kiem tra (JS
        // shouldSkipSelfEvent chi bo qua khi allowSelfAnti=false).
        h.allow_self_anti = true;
        let event = json!({"threadId": "G1", "isSelf": true, "data": {"uidFrom": "BOT1", "dName": "Bot", "msgType": "chat.text", "content": {"title": "xem https://example.com"}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h.plan(AntiEventType::Message, &event);
        let actions = actions_of(&out).expect("bot tu gui link van bi xoa");
        assert!(has_delete(actions));
        assert!(!has_kick(actions), "tin bot tu gui khong kick");
        assert!(
            !h.state.warnings.contains_key("anti_link_warnings"),
            "tin bot tu gui khong ghi canh cao"
        );
    }

    #[test]
    fn canh_cao_3_roi_kick_lan_4() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        for i in 1..=4 {
            h.now_ms += 1000;
            let out = h.plan(AntiEventType::Message, &ev_text("xem https://example.com"));
            let actions = actions_of(&out).expect("phai chan link");
            assert!(has_delete(actions));
            if i < 4 {
                assert!(!has_kick(actions), "lan {i} chi canh cao");
            } else {
                assert!(has_kick(actions), "lan 4 phai kick");
            }
        }
        assert_eq!(
            h.state.warnings.get("anti_link_warnings"),
            Some(&[("U1".to_string(), 3u8)].into_iter().collect()),
            "counter giu 3 cho toi khi router kick xong moi xoa (nhu JS)"
        );
    }

    #[test]
    fn tin_bot_gui_bo_qua_khi_khong_allow_self() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        let event = json!({"threadId": "G1", "isSelf": true, "data": {"uidFrom": "U9", "dName": "Khac", "msgType": "chat.text", "content": {"title": "xem https://example.com"}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h.plan(AntiEventType::Message, &event);
        assert!(is_ignore(&out), "tin isSelf khong phai bot phai bo qua: {out:?}");
    }

    // Hồi quy: Zalo trả uidFrom="0" cho tin do chính acc bot gửi.
    // "0" chỉ được bỏ qua cứng khi allow_self_anti=false; khi =true
    // (config.toml) thì tin self vẫn bị anti kiểm tra như tin thường.
    #[test]
    fn uid_0_khong_skip_khi_allow_self_anti() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        h.allow_self_anti = true;
        let event = json!({"threadId": "G1", "isSelf": true, "data": {"uidFrom": "0", "dName": "Bot", "msgType": "chat.text", "content": {"title": "xem https://example.com"}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h.plan(AntiEventType::Message, &event);
        let actions = actions_of(&out).expect("uid 0 + allow_self_anti=true: link van bi xoa");
        assert!(has_delete(actions));
    }

    #[test]
    fn uid_0_skip_khi_khong_allow_self_anti() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        h.allow_self_anti = false;
        let event = json!({"threadId": "G1", "isSelf": true, "data": {"uidFrom": "0", "dName": "Bot", "msgType": "chat.text", "content": {"title": "xem https://example.com"}, "cliMsgId": "c1", "msgId": "m1"}});
        let out = h.plan(AntiEventType::Message, &event);
        assert!(is_ignore(&out), "uid 0 + allow_self_anti=false phai bo qua: {out:?}");
    }

    #[test]
    fn khong_phai_nhom_bo_qua() {
        let mut h = Harness::new();
        h.flags.anti_link = true;
        let event = ev_text("xem https://example.com");
        let out = plan_anti_event(AntiInput {
            event_type: AntiEventType::Message,
            event: &event,
            is_group: false,
            flags: &h.flags,
            state: &mut h.state,
            rates: &mut h.rates,
            echo: &mut h.echo,
            recall: &mut h.recall,
            bot_role: h.bot_role,
            bot_own_id: &h.bot_own_id,
            allow_self_anti: false,
            cached_undo: None,
            badwords: &h.badwords,
            now_ms: h.now_ms,
        });
        assert!(is_ignore(&out));
    }

    // -- join ----------------------------------------------------------------

    #[test]
    fn anti_join_lan_dau_chi_lap_moc_vao_lai_canh_cao_roi_kick() {
        let mut h = Harness::new();
        h.flags.anti_join = true;
        // Lần 1: lập mốc.
        let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        assert!(is_ignore(&out), "lan dau chi lap moc: {out:?}");
        assert_eq!(h.state.join_history.get("U9").map(|v| v.len()), Some(1));
        // Vào lại 3 lần trong 10 phút: cảnh cáo 1, 2, 3.
        for expected in 1..=3u8 {
            h.now_ms += 60_000;
            let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
            let actions = actions_of(&out).expect("vao lai phai canh cao");
            assert!(!has_kick(actions), "vao lai lan {expected} chi canh cao");
            assert_eq!(
                h.state.join_warnings.get("U9").copied(),
                Some(expected),
                "canh cao lan {expected}"
            );
        }
        // Lần thứ 5 (vào lại lần 4): kick + action xoa lich su (router xoa
        // sau khi kick thanh cong, nhu JS — state trong plan giu nguyen).
        h.now_ms += 60_000;
        let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        let actions = actions_of(&out).expect("vao lai lan 4 phai kick");
        assert!(has_kick(actions));
        assert!(actions.iter().any(|a| matches!(
            a,
            AntiAction::ClearJoinRecord { user_id } if user_id == "U9"
        )));
    }

    #[test]
    fn anti_join_qua_10_phut_tinh_lai_tu_dau() {
        let mut h = Harness::new();
        h.flags.anti_join = true;
        let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        assert!(is_ignore(&out));
        h.now_ms += 11 * 60_000;
        let out2 = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        assert!(is_ignore(&out2), "qua 10 phut thi tinh lai tu dau: {out2:?}");
    }

    #[test]
    fn anti_join_bot_khong_qtv_bo_qua() {
        let mut h = Harness::new();
        h.flags.anti_join = true;
        h.bot_role = BotRole::Member;
        let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        assert!(is_ignore(&out));
    }

    // -- reaction ------------------------------------------------------------

    #[test]
    fn anti_reaction_qua_5_lan_10_giay() {
        let mut h = Harness::new();
        h.flags.anti_reaction = true;
        for i in 1..=6 {
            h.now_ms += 1000;
            let out = h.plan(AntiEventType::Reaction, &ev_reaction());
            if i <= 5 {
                assert!(is_ignore(&out), "reaction {i} chua vuot nguong");
            } else {
                let actions = actions_of(&out).expect("reaction thu 6 phai canh cao");
                assert!(!has_kick(actions));
                assert_eq!(h.state.warnings["anti_reaction_warnings"]["U1"], 1);
            }
        }
    }

    #[test]
    fn anti_reaction_duoi_nguong_khong_chan() {
        let mut h = Harness::new();
        h.flags.anti_reaction = true;
        for i in 1..=5 {
            h.now_ms += 3000;
            let out = h.plan(AntiEventType::Reaction, &ev_reaction());
            assert!(is_ignore(&out), "reaction {i} trong 15s khong vuot 5/10s");
        }
    }

    // -- undo (anti-recall) --------------------------------------------------

    #[test]
    fn anti_undo_khoi_phuc_tin_chu() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = cached_text();
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("phai khoi phuc tin da thu hoi");
        let text = actions.iter().find_map(|a| match a {
            AntiAction::SendRestoreText { text, .. } => Some(text.clone()),
            _ => None,
        });
        let text = text.expect("phai co SendRestoreText");
        assert!(text.contains("hello world"), "noi dung khoi phuc: {text}");
        assert!(text.contains("An"), "ten nguoi gui: {text}");
    }

    #[test]
    fn anti_undo_khoi_phuc_anh() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = json!({"threadId": "G1", "uidFrom": "U1", "dName": "An", "msgType": "chat.photo", "content": {"title": "anh", "href": "https://example.com/a.jpg"}, "timestamp": 1700000000000i64});
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("phai khoi phuc anh");
        assert!(actions.iter().any(|a| matches!(
            a,
            AntiAction::SendRestorePhoto { image_url, .. } if image_url == "https://example.com/a.jpg"
        )));
    }

    #[test]
    fn anti_undo_ghi_lich_su_thu_hoi_dau_danh_sach() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = json!({"threadId": "G1", "uidFrom": "U1", "dName": "An", "msgType": "webchat", "cliMsgId": "c9", "content": "hello world", "timestamp": 1700000000000i64});
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("phai khoi phuc tin da thu hoi");
        // RecordRecall phải đứng ĐẦU để lịch sử được ghi trước khi gửi khôi phục.
        let first = actions.first().expect("phai co action");
        let msg = match first {
            AntiAction::RecordRecall { msg } => msg,
            other => panic!("action dau phai la RecordRecall, got {other:?}"),
        };
        assert_eq!(msg.cli_msg_id, "c9");
        assert_eq!(msg.uid_from, "U1");
        assert_eq!(msg.sender_name, "An");
        assert_eq!(msg.text, "hello world");
        assert_eq!(msg.recalled_ms, h.now_ms);
        // Vẫn có text khôi phục sau đó.
        assert!(actions
            .iter()
            .any(|a| matches!(a, AntiAction::SendRestoreText { .. })));
    }

    #[test]
    fn anti_undo_khong_cli_thi_khong_ghi_lich_su_mu() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        // cached_text() không có cliMsgId → khôi phục vẫn chạy nhưng
        // không ghi lịch sử (không có id để dedupe/tra cứu).
        let cached = cached_text();
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("phai khoi phuc tin da thu hoi");
        assert!(!actions
            .iter()
            .any(|a| matches!(a, AntiAction::RecordRecall { .. })));
    }

    #[test]
    fn anti_undo_khoi_phuc_file_kem_text_giai_thich() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = json!({"threadId": "G1", "uidFrom": "U1", "dName": "An", "msgType": "share.file", "content": {"cliMsgId": "f1", "title": "tai-lieu.pdf", "href": "https://example.com/f.pdf"}, "timestamp": 1700000000000i64});
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("phai khoi phuc file");
        // Text giải thích đứng TRƯỚC file (như video/sticker/voice).
        let text_pos = actions
            .iter()
            .position(|a| matches!(a, AntiAction::SendRestoreText { .. }))
            .expect("file khoi phuc phai kem text giai thich");
        let file_pos = actions
            .iter()
            .position(|a| matches!(a, AntiAction::SendRestoreFile { .. }))
            .expect("phai co SendRestoreFile");
        assert!(text_pos < file_pos, "text giai thich phai gui truoc file");
        // RecordRecall vẫn đứng đầu.
        assert!(matches!(
            actions.first(),
            Some(AntiAction::RecordRecall { .. })
        ));
    }

    #[test]
    fn anti_undo_khong_cache_bo_qua() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let out = h.plan(AntiEventType::Undo, &ev_undo());
        assert!(is_ignore(&out), "khong co cache thi bo qua: {out:?}");
    }

    #[test]
    fn anti_undo_sai_nhom_bo_qua() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = json!({"threadId": "G2", "uidFrom": "U1", "dName": "An", "msgType": "chat.text", "content": {"title": "hi"}, "timestamp": 1700000000000i64});
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        assert!(is_ignore(&out));
    }

    #[test]
    fn thu_hoi_chu_dong_bo_qua() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        h.recall.remember("G1", "c1", h.now_ms);
        let cached = cached_text();
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        assert!(is_ignore(&out), "tin bot tu thu hoi thi bo qua: {out:?}");
    }

    // -- danger link / URL scan ----------------------------------------------

    #[test]
    fn danger_link_moi_nhom_chan_ngay() {
        let mut h = Harness::new();
        h.flags.anti_danger_link = true;
        let out = h.plan(
            AntiEventType::Message,
            &ev_text("vao nhom https://zalo.me/g/abc123 nhe"),
        );
        assert!(has_delete(actions_of(&out).expect("link moi nhom phai chan ngay")));
    }

    #[test]
    fn url_chua_biet_can_scan_roi_an_toan_di_tiep() {
        let mut h = Harness::new();
        h.flags.anti_danger_link = true;
        let event = ev_text("xem https://unknown.example/x");
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedUrlScan(p) => p,
            other => panic!("phai tra NeedUrlScan, got {other:?}"),
        };
        assert_eq!(pending.urls, vec!["https://unknown.example/x".to_string()]);
        // Quét xong an toàn, anti_link tắt → không vi phạm.
        let out2 = h.plan_with(AntiEventType::Message, &event, None, Some(pending), None);
        assert!(is_ignore(&out2), "url an toan thi khong chan: {out2:?}");
    }

    #[test]
    fn url_scan_khong_an_toan_chan() {
        let mut h = Harness::new();
        h.flags.anti_danger_link = true;
        let event = ev_text("xem https://unknown.example/x");
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedUrlScan(p) => p,
            other => panic!("phai tra NeedUrlScan, got {other:?}"),
        };
        let out2 = h.plan_with(
            AntiEventType::Message,
            &event,
            None,
            Some(pending),
            Some("https://unknown.example/x".to_string()),
        );
        assert!(has_delete(actions_of(&out2).expect("url khong an toan phai chan")));
    }

    #[test]
    fn url_da_cache_an_toan_khong_can_scan() {
        let mut h = Harness::new();
        h.flags.anti_danger_link = true;
        h.rates
            .url_scan_store("https://safe.example/x", false, h.now_ms);
        let out = h.plan(
            AntiEventType::Message,
            &ev_text("xem https://safe.example/x"),
        );
        assert!(is_ignore(&out), "url da cache an toan thi khong scan lai: {out:?}");
    }

    #[test]
    fn url_da_cache_khong_an_toan_chan_ngay() {
        let mut h = Harness::new();
        h.flags.anti_danger_link = true;
        h.rates
            .url_scan_store("https://bad.example/x", true, h.now_ms);
        let out = h.plan(
            AntiEventType::Message,
            &ev_text("xem https://bad.example/x"),
        );
        assert!(has_delete(actions_of(&out).expect("url cache khong an toan phai chan")));
    }

    // -- QR trong ảnh ----------------------------------------------------------

    #[test]
    fn anti_qr_anh_can_giai_ma() {
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let out = h.plan(AntiEventType::Message, &ev_photo());
        match out {
            AntiOutcome::NeedQrDecode(p) => {
                assert_eq!(p.image_url, "https://example.com/a.jpg");
            }
            other => panic!("phai tra NeedQrDecode, got {other:?}"),
        }
    }

    #[test]
    fn anti_qr_co_qr_chan_khong_qr_di_tiep() {
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = ev_photo();
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedQrDecode(p) => p,
            other => panic!("phai tra NeedQrDecode, got {other:?}"),
        };
        let out2 = apply_qr_verdict(
            AntiInput {
                event_type: AntiEventType::Message,
                event: &event,
                is_group: true,
                flags: &h.flags,
                state: &mut h.state,
                rates: &mut h.rates,
                echo: &mut h.echo,
                recall: &mut h.recall,
                bot_role: h.bot_role,
                bot_own_id: &h.bot_own_id,
                allow_self_anti: false,
                cached_undo: None,
                badwords: &h.badwords,
                now_ms: h.now_ms,
            },
            pending,
            true,
        );
        assert!(has_delete(actions_of(&out2).expect("anh co QR phai chan")));
    }

    #[test]
    fn anti_qr_khong_qr_khong_chan() {
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = ev_photo();
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedQrDecode(p) => p,
            other => panic!("phai tra NeedQrDecode, got {other:?}"),
        };
        let out2 = apply_qr_verdict(
            AntiInput {
                event_type: AntiEventType::Message,
                event: &event,
                is_group: true,
                flags: &h.flags,
                state: &mut h.state,
                rates: &mut h.rates,
                echo: &mut h.echo,
                recall: &mut h.recall,
                bot_role: h.bot_role,
                bot_own_id: &h.bot_own_id,
                allow_self_anti: false,
                cached_undo: None,
                badwords: &h.badwords,
                now_ms: h.now_ms,
            },
            pending,
            false,
        );
        assert!(is_ignore(&out2), "anh khong co QR thi khong chan: {out2:?}");
    }

    #[test]
    fn anti_photo_uu_tien_hon_anti_qr() {
        let mut h = Harness::new();
        h.flags.anti_photo = true;
        h.flags.anti_qr = true;
        let out = h.plan(AntiEventType::Message, &ev_photo());
        assert!(has_delete(actions_of(&out).expect("anti_photo chan thang, khong can giai ma QR")));
    }

    #[test]
    fn get_image_url_doc_field_goc_va_chuoi_json() {
        // Ảnh Zalo mang URL ở photoUrl/oriUrl/normalUrl (không phải
        // href) vẫn phải tìm thấy để anti_qr/anti_nude quét được.
        let d = json!({"msgType": "chat.photo", "content": {"title": "", "photoUrl": "https://example.com/ori.jpg", "thumb": "https://example.com/t.jpg"}});
        assert_eq!(
            get_image_url(&d).as_deref(),
            Some("https://example.com/ori.jpg")
        );
        let d = json!({"msgType": "chat.photo", "content": {"title": "", "normalUrl": "https://example.com/n.jpg"}});
        assert_eq!(get_image_url(&d).as_deref(), Some("https://example.com/n.jpg"));
        // content là chuỗi JSON (dạng attachment Zalo hay trả).
        let d = json!({"msgType": "chat.photo", "content": "{\"href\": \"https://example.com/s.jpg\", \"thumb\": \"https://example.com/t.jpg\"}"});
        assert_eq!(get_image_url(&d).as_deref(), Some("https://example.com/s.jpg"));
        // Không có URL nào → None như cũ.
        let d = json!({"msgType": "chat.photo", "content": {"title": ""}});
        assert_eq!(get_image_url(&d), None);
        // href vẫn ưu tiên sau bản gốc: có cả oriUrl lẫn href → oriUrl.
        let d = json!({"msgType": "chat.photo", "content": {"oriUrl": "https://example.com/o.jpg", "href": "https://example.com/h.jpg"}});
        assert_eq!(get_image_url(&d).as_deref(), Some("https://example.com/o.jpg"));
    }

    #[test]
    fn anti_qr_anh_khong_url_bao_ly_do_ro() {
        // anti_qr BẬT, ảnh không có URL → Ignore phải mang lý do riêng
        // (qr-khong-co-url-anh), không phải khong-vi-pham chung chung.
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.photo", "content": {"title": ""}, "cliMsgId": "c1", "msgId": "m1"}});
        match h.plan(AntiEventType::Message, &event) {
            AntiOutcome::Ignore { reason, .. } => {
                assert_eq!(reason, "qr-khong-co-url-anh");
            }
            other => panic!("phai tra Ignore qr-khong-co-url-anh, got {other:?}"),
        }
    }

    #[test]
    fn anti_qr_khong_qtv_bao_ly_do_ro() {
        // anti_qr BẬT nhưng bot không có QTV → quét bị bỏ qua, lý do rõ.
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        h.bot_role = BotRole::Member;
        match h.plan(AntiEventType::Message, &ev_photo()) {
            AntiOutcome::Ignore { reason, .. } => {
                assert_eq!(reason, "qr-bot-chua-co-qtv");
            }
            other => panic!("phai tra Ignore qr-bot-chua-co-qtv, got {other:?}"),
        }
    }

    #[test]
    fn anti_qr_anh_field_oriurl_van_quet() {
        // Ảnh chỉ có oriUrl (không href) vẫn phải ra NeedQrDecode.
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = json!({"threadId": "G1", "isSelf": false, "data": {"uidFrom": "U1", "dName": "An", "msgType": "chat.photo", "content": {"title": "", "oriUrl": "https://example.com/o.jpg"}, "cliMsgId": "c1", "msgId": "m1"}});
        match h.plan(AntiEventType::Message, &event) {
            AntiOutcome::NeedQrDecode(p) => {
                assert_eq!(p.image_url, "https://example.com/o.jpg");
            }
            other => panic!("phai tra NeedQrDecode, got {other:?}"),
        }
    }

    #[test]
    fn get_image_url_doc_du_dang_url_anh() {
        // href cũ vẫn đọc được.
        let data = json!({"content": {"title": "", "href": "https://example.com/a.jpg"}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/a.jpg")
        );
        // photoUrl dạng chuỗi (không có href).
        let data = json!({"content": {"photoUrl": "https://example.com/p.jpg"}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/p.jpg")
        );
        // photoUrl dạng object {oriUrl, normalUrl} → lấy oriUrl (gốc).
        let data = json!({"content": {"photoUrl": {"normalUrl": "https://example.com/n.jpg", "oriUrl": "https://example.com/o.jpg"}}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/o.jpg")
        );
        // oriUrl / normalUrl / thumbUrl trực tiếp.
        let data = json!({"content": {"oriUrl": "https://example.com/o.jpg"}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/o.jpg")
        );
        // attach là chuỗi JSON chứa photoUrl.
        let data = json!({"content": {"attach": "{\"photoUrl\": \"https://example.com/a.jpg\", \"thumbUrl\": \"https://example.com/t.jpg\"}"}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/a.jpg")
        );
        // attachments[] có href.
        let data =
            json!({"content": {"attachments": [{"href": "https://example.com/att.jpg"}]}});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/att.jpg")
        );
        // content là chuỗi JSON.
        let data = json!({"content": "{\"href\": \"https://example.com/s.jpg\"}"});
        assert_eq!(
            get_image_url(&data).as_deref(),
            Some("https://example.com/s.jpg")
        );
        // Không có URL nào → None (không panic, pipeline đi tiếp).
        let data = json!({"content": {"title": "chi co chu"}});
        assert_eq!(get_image_url(&data), None);
        let data = json!({"content": "chi la text"});
        assert_eq!(get_image_url(&data), None);
    }

    #[test]
    fn anti_qr_anh_photourl_cung_can_giai_ma() {
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = ev_kind(
            "chat.photo",
            json!({"title": "", "photoUrl": "https://example.com/qr.jpg"}),
        );
        match h.plan(AntiEventType::Message, &event) {
            AntiOutcome::NeedQrDecode(p) => {
                assert_eq!(p.image_url, "https://example.com/qr.jpg");
            }
            other => panic!("anh photoUrl phai tra NeedQrDecode, got {other:?}"),
        }
    }

    #[test]
    fn anti_qr_anh_attach_chuoi_json_cung_can_giai_ma() {
        let mut h = Harness::new();
        h.flags.anti_qr = true;
        let event = ev_kind(
            "chat.photo",
            json!({"title": "", "attach": "{\"oriUrl\": \"https://example.com/qr2.jpg\"}"}),
        );
        match h.plan(AntiEventType::Message, &event) {
            AntiOutcome::NeedQrDecode(p) => {
                assert_eq!(p.image_url, "https://example.com/qr2.jpg");
            }
            other => panic!("anh attach JSON phai tra NeedQrDecode, got {other:?}"),
        }
    }

    #[test]
    fn anti_nude_anh_photourl_object_can_ai() {
        let mut h = Harness::new();
        h.flags.anti_nude = true;
        let event = ev_kind(
            "chat.photo",
            json!({"title": "", "photoUrl": {"normalUrl": "https://example.com/n.jpg"}}),
        );
        match h.plan(AntiEventType::Message, &event) {
            AntiOutcome::NeedAiCheck(p) => {
                assert_eq!(p.image_url, "https://example.com/n.jpg");
            }
            other => panic!("anh photoUrl object phai tra NeedAiCheck, got {other:?}"),
        }
    }

    // -- undo ảnh: chat.image + photoUrl -------------------------------------

    #[test]
    fn undo_anh_chat_image_photourl_khoi_phuc_anh() {
        let mut h = Harness::new();
        h.flags.anti_undo = true;
        let cached = json!({"threadId": "G1", "uidFrom": "U1", "dName": "An", "msgType": "chat.image", "content": {"title": "", "photoUrl": "https://example.com/pic.jpg"}, "timestamp": 1700000000000i64});
        let out = h.plan_cached(AntiEventType::Undo, &ev_undo(), Some(&cached));
        let actions = actions_of(&out).expect("undo anh chat.image phai khoi phuc");
        assert!(
            actions.iter().any(|a| matches!(
                a,
                AntiAction::SendRestorePhoto { image_url, .. } if image_url == "https://example.com/pic.jpg"
            )),
            "phai co SendRestorePhoto dung URL photoUrl, got {actions:?}"
        );
    }

    #[test]
    fn join_notice_co_member_uid_de_tag() {
        let mut h = Harness::new();
        h.flags.anti_join = true;
        let _ = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        h.now_ms += 60_000;
        let out = h.plan(AntiEventType::GroupJoin, &ev_join("U9"));
        let actions = actions_of(&out).expect("vao lai phai canh cao");
        assert!(
            actions.iter().any(|a| matches!(
                a,
                AntiAction::SendJoinNotice { data, .. } if data.member_uid == "U9" && data.member_name == "Moi"
            )),
            "join notice phai mang member_uid de tag, got {actions:?}"
        );
    }

    // -- nude AI ---------------------------------------------------------------

    #[test]
    fn anti_nude_anh_can_ai() {
        let mut h = Harness::new();
        h.flags.anti_nude = true;
        let out = h.plan(AntiEventType::Message, &ev_photo());
        match out {
            AntiOutcome::NeedAiCheck(p) => {
                assert_eq!(p.image_url, "https://example.com/a.jpg");
                assert_eq!(p.check_id, "G1:c1");
            }
            other => panic!("phai tra NeedAiCheck, got {other:?}"),
        }
    }

    #[test]
    fn anti_nude_khong_qtv_dung_pipeline() {
        let mut h = Harness::new();
        h.flags.anti_nude = true;
        h.bot_role = BotRole::Member;
        let out = h.plan(AntiEventType::Message, &ev_photo());
        assert!(is_ignore(&out), "khong QTV thi dung pipeline o nude: {out:?}");
    }

    #[test]
    fn apply_ai_verdict_18_chan() {
        let mut h = Harness::new();
        h.flags.anti_nude = true;
        let event = ev_photo();
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedAiCheck(p) => p,
            other => panic!("phai tra NeedAiCheck, got {other:?}"),
        };
        let out2 = apply_ai_verdict(
            AntiInput {
                event_type: AntiEventType::Message,
                event: &event,
                is_group: true,
                flags: &h.flags,
                state: &mut h.state,
                rates: &mut h.rates,
                echo: &mut h.echo,
                recall: &mut h.recall,
                bot_role: h.bot_role,
                bot_own_id: &h.bot_own_id,
                allow_self_anti: false,
                cached_undo: None,
                badwords: &h.badwords,
                now_ms: h.now_ms,
            },
            pending,
            true,
            0.95,
        );
        let actions = actions_of(&out2).expect("anh 18+ phai chan");
        assert!(has_delete(actions));
        assert!(actions.iter().any(|a| matches!(
            a,
            AntiAction::SendNudeNotice { data, .. } if data.score_pct == 95
        )));
    }

    #[test]
    fn apply_ai_verdict_sach_di_tiep() {
        let mut h = Harness::new();
        h.flags.anti_nude = true;
        let event = ev_photo();
        let out = h.plan(AntiEventType::Message, &event);
        let pending = match out {
            AntiOutcome::NeedAiCheck(p) => p,
            other => panic!("phai tra NeedAiCheck, got {other:?}"),
        };
        let out2 = apply_ai_verdict(
            AntiInput {
                event_type: AntiEventType::Message,
                event: &event,
                is_group: true,
                flags: &h.flags,
                state: &mut h.state,
                rates: &mut h.rates,
                echo: &mut h.echo,
                recall: &mut h.recall,
                bot_role: h.bot_role,
                bot_own_id: &h.bot_own_id,
                allow_self_anti: false,
                cached_undo: None,
                badwords: &h.badwords,
                now_ms: h.now_ms,
            },
            pending,
            false,
            0.0,
        );
        assert!(is_ignore(&out2), "anh sach thi khong chan: {out2:?}");
    }

    // -- spam burst ------------------------------------------------------------

    #[test]
    fn sticker_spam_6_cai_4_giay() {
        let mut h = Harness::new();
        h.flags.anti_sticker_spam = true;
        let event = ev_kind("chat.sticker", json!({"id": "7", "catId": 1, "type": 1}));
        for i in 1..=6 {
            h.now_ms += 500;
            let out = h.plan(AntiEventType::Message, &event);
            if i <= 5 {
                assert!(is_ignore(&out), "sticker {i} chua vuot nguong");
            } else {
                let actions = actions_of(&out).expect("sticker thu 6 phai chan");
                assert!(has_delete(actions));
            }
        }
    }

    #[test]
    fn spam_6_tin_5_giay() {
        let mut h = Harness::new();
        h.flags.anti_spam = true;
        for i in 1..=6 {
            h.now_ms += 500;
            let out = h.plan(AntiEventType::Message, &ev_text("spam"));
            if i <= 5 {
                assert!(is_ignore(&out), "tin {i} chua vuot nguong");
            } else {
                let actions = actions_of(&out).expect("tin thu 6 phai chan");
                assert!(has_delete(actions));
                // Xóa cả 6 tin (bao gồm tin hiện tại).
                let deletes = actions
                    .iter()
                    .filter(|a| matches!(a, AntiAction::DeleteMessage { .. }))
                    .count();
                assert_eq!(deletes, 6, "phai xoa ca 6 tin spam");
            }
        }
    }

    #[test]
    fn spam_chi_tinh_tin_text() {
        let mut h = Harness::new();
        h.flags.anti_spam = true;
        // 6 tin ảnh liên tiếp không tính vào spam chữ.
        for _ in 1..=6 {
            h.now_ms += 500;
            let out = h.plan(AntiEventType::Message, &ev_photo());
            assert!(is_ignore(&out));
        }
    }

    // -- render notice / format ------------------------------------------------

    #[test]
    fn render_violation_notice_text() {
        let data = ViolationNoticeData {
            member_name: "An".to_string(),
            member_uid: "U1".to_string(),
            reason: "không được gửi link trong nhóm này.".to_string(),
            bot_authored: false,
            warned_count: Some(2),
            should_kick: false,
            persist_error: None,
        };
        let delete = DeleteReport { attempted: 1, deleted: 1, first_error: None };
        let kick = KickReport::default();
        let text = render_violation_notice(&data, &delete, &kick).0;
        assert!(text.contains("An"));
        assert!(text.contains("Cảnh cáo lần 2/3"));
        assert!(text.contains("không được gửi link"));
        let kicked = ViolationNoticeData {
            warned_count: None,
            should_kick: true,
            ..data
        };
        let text2 = render_violation_notice(&kicked, &delete, &kick).0;
        assert!(text2.contains("kick thành viên"));
    }

    #[test]
    fn render_nude_notice_text() {
        let data = NudeNoticeData {
            member_name: "An".to_string(),
            member_uid: "U1".to_string(),
            score_pct: 95,
            bot_authored: false,
            warned_count: Some(1),
            should_kick: false,
            persist_error: None,
            cleanup_error: None,
        };
        let delete = DeleteReport { attempted: 1, deleted: 1, first_error: None };
        let kick = KickReport::default();
        let text = render_nude_notice(&data, &delete, &kick).0;
        assert!(text.contains("95%"));
        assert!(text.contains("1/3"));
    }

    #[test]
    fn format_vn_timestamp_biet_truoc() {
        // 2023-11-14T22:13:20Z = 2023-11-15 05:13:20 giờ VN.
        // JS: toLocaleString("vi-VN", { timeZone: "Asia/Ho_Chi_Minh" })
        // cho dạng "15/11/2023, 05:13:20".
        assert_eq!(
            format_vn_timestamp(1_700_000_000_000),
            "15/11/2023, 05:13:20"
        );
        assert_eq!(format_vn_timestamp(0), "01/01/1970, 07:00:00");
    }

    #[test]
    fn format_undo_message_biet_truoc() {
        let text = format_undo_message("An", 1_700_000_000_000, 1_700_000_060_000, "hello");
        assert!(text.contains("👤 An"));
        assert!(text.contains("15/11/2023, 05:13:20"));
        assert!(text.contains("hello"));
    }

    #[test]
    fn flags_relevant_keys_theo_loai_su_kien() {
        let mut flags = AntiFlags::default();
        flags.anti_join = true;
        assert!(flags.any_relevant(AntiEventType::GroupJoin));
        assert!(!flags.any_relevant(AntiEventType::Message));
        assert!(!flags.any_relevant(AntiEventType::Undo));
        flags.anti_link = true;
        assert!(flags.any_relevant(AntiEventType::Message));
        flags.anti_undo = true;
        assert!(flags.any_relevant(AntiEventType::Undo));
        flags.anti_reaction = true;
        assert!(flags.any_relevant(AntiEventType::Reaction));
    }
}
