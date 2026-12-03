//! anti — nhóm lệnh Anti: hub `anti` + 22 lệnh toggle.
//!
//! Port từ `plugins/commands/anti.js`, `plugins/commands/anti*.js` và
//! `src/application/moderation/antiToggle.js`. Giữ nguyên tên lệnh, role,
//! câu trả lời y hệt bản JS.
//!
//! ## Phạm vi: toggle ghi cờ + pipeline thực thi
//! Mỗi lệnh toggle chỉ ghi 1 flag on/off vào ThreadData của nhóm. Phần
//! thực thi kiểm tra/xóa/kick (`handleAntiEvent` trong `anti.js`: anti link,
//! photo, video, word, nude AI, join, reaction, undo...) nằm trong
//! [`handle::plan_anti_event`] — `apps/john-tran/src/listen.rs` gọi nó qua
//! `enforce_anti` cho mọi tin/sự kiện nhóm khi nhóm đang BẬT bot
//! (`bot_enabled`) và tài khoản bot có QTV trong nhóm; thiếu một trong hai
//! thì quy tắc khớp cũng bị bỏ qua (log lý do `bot-chua-co-qtv` /
//! `khong-co-co-bat`). State cảnh cáo/join bền theo nhóm (store key
//! `anti_state:<thread_id>`, xem [`state`]).
//!
//! ## Thiết kế: logic thuần, không dep
//! Crate này không phụ thuộc store hay Zalo API để router có thể gọi
//! in-process mà không tạo vòng dep. Luồng nối dây (do worker router làm):
//! 1. Router đọc ThreadData qua `ThreadStore::get_data(thread_id)`.
//! 2. Router tra cứu `is_admin` (uid có trong `config.admin_bot`) và
//!    `bot_role` (`getBotGroupRole`), `has_ai_key` từ env
//!    `OPENAI_API_KEY`/`ANTINUDE_OPENAI_API_KEY`.
//! 3. Router gọi [`toggle::plan_toggle`] (hoặc [`hub::plan_hub` cho lệnh `anti`).
//! 4. Nếu kết quả là `Save` thì ghi cờ vào ThreadData rồi gọi
//!    `ThreadStore::set_data`, sau đó gửi thẻ thông báo (`notice`).
//! 5. Nếu kết quả là `Send` (text trả lời / hướng dẫn ngắn khi gõ sai)
//!    hoặc `ShowMenu` (menu text fallback) thì gửi text, không lưu gì.
//!
//! ## ThreadData cần bổ sung
//! `ThreadData` hiện chỉ có field `anti_spam`. Để đủ 21 cờ phân biệt cần
//! thêm 20 field bool sau (xem [`features::ALL_KEYS`]):
//! `anti_card`, `anti_doodle`, `anti_file`, `anti_gif`, `anti_danger_link`,
//! `anti_join`, `anti_link`, `anti_location`, `anti_nude`, `anti_other`,
//! `anti_photo`, `anti_qr`, `anti_reaction`, `anti_undo`, `anti_sticker`,
//! `anti_sticker_spam`, `anti_taghide`, `anti_video`, `anti_voice`,
//! `anti_word`.
//!
//! ## Các lệnh đã port (role 0, cooldown: toggle 1s, hub 2s)
//! - Hub: `anti` (action `link`|`undo`|`spam` + `on`|`off`; không có args
//!   thì vẽ ảnh bảng Bảo vệ nhóm, action/mode sai thì chỉ text hướng dẫn).
//! - Toggle: `anticard`, `antidoodle`, `antifile`, `antigif`, `antiinvite`,
//!   `antijoin`, `antilink`, `antilocation`, `antinude`, `antiother`,
//!   `antiphoto`, `antiqr`, `antireaction`, `antirecall`, `antisex`,
//!   `antispam`, `antistk`, `antistklag`, `antitaghide`, `antivideo`,
//!   `antivoice`, `antiword`.
//! - `antisex` và `antinude` chung key `anti_nude` y hệt bản JS.

pub mod ai_check;
pub mod extra_words;
pub mod features;
pub mod handle;
pub mod hub;
pub mod qr_scan;
pub mod recall_log;
pub mod state;
pub mod toggle;
pub mod url_scan;

pub use ai_check::{
    api_key_from_env, clamp_threshold, has_ai_key, is_explicit_adult_image,
    moderate_image_bytes, moderate_image_url, moderation_request_body, parse_moderation_result,
    AiCheckConfig, AiCheckError, AiVerdict, AI_CHECK_MODEL, AI_CHECK_THRESHOLD_MAX,
    AI_CHECK_THRESHOLD_MIN, AI_CHECK_TIMEOUT_MS, OPENAI_MODERATION_URL,
};
pub use features::{feature, AntiFeature, FEATURES, ALL_KEYS};
pub use handle::{
    apply_ai_verdict, apply_qr_verdict, apply_url_scan, format_undo_message,
    format_vn_timestamp, get_image_url, image_url_from_content, plan_anti_event, AntiAction, AntiEventType, AntiFlags, AntiInput,
    AntiOutcome, AntiRates, AntiSelfEcho, AntiState, IntentionalRecall, JoinNoticeData,
    MsgRef, NudeNoticeData, PendingAiCheck, PendingQrDecode, PendingUrlScan,
    PendingViolation, ReactionNoticeData, ViolationNoticeData, ANTI_JOIN_WINDOW_MS,
    ANTI_NUDE_SEXUAL_THRESHOLD_DEFAULT, ANTI_NUDE_WARNING_LIMIT, ANTI_QR_MAX_IMAGE_BYTES,
    ANTI_REACTION_LIMIT, ANTI_REACTION_WINDOW_MS, ANTI_SELF_ECHO_LIMIT,
    ANTI_SELF_ECHO_TTL_MS, ANTI_SPAM_LIMIT, ANTI_SPAM_WINDOW_MS,
    ANTI_STICKER_SPAM_LIMIT, ANTI_STICKER_SPAM_WINDOW_MS, INTENTIONAL_RECALL_MAX,
    INTENTIONAL_RECALL_TTL_MS, URL_SCAN_CACHE_MAX, URL_SCAN_SAFE_TTL_MS,
    URL_SCAN_UNSAFE_TTL_MS, WARNING_MAP_MAX,
};
pub use recall_log::{
    recall_log_key, RecalledMessage, RecallLog, RECALL_LOG_KEY_PREFIX, RECALL_LOG_MAX,
    RECALL_LOG_TTL_MS,
};
pub use hub::{
    build_menu_text, bot_role_notice, display_tag, hub_key, HubInput, HubOutcome, MenuItem,
    MENU_ITEMS, HUB_USAGE,
};
pub use qr_scan::{
    decode_qr_from_bytes, decode_qr_from_image_url, download_image_bytes, image_contains_qr,
    DownloadedImage, QrScanConfig, QrScanError, QR_DOWNLOAD_TIMEOUT_MS,
};
pub use state::{
    anti_state_key, clear_join, clear_warning, from_json, from_json_str, record_join,
    record_warning, to_json, to_json_string, AntiStateStore, JoinOutcome,
    ANTI_JOIN_HISTORY_MAX, ANTI_STATE_KEY_PREFIX,
};
pub use toggle::{
    bot_role_of, json_id_matches, json_id_nonempty, plan_toggle, BotRole, ToggleInput,
    ToggleNotice, ToggleOutcome,
};
pub use url_scan::{
    scan_one_url, scan_result_is_unsafe, scan_urls_first_unsafe, UrlScanError, UrlScanFailure,
    UrlScanOutcome, UrlScanner,
};
