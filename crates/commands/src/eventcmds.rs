//! Lệnh và policy sự kiện nhóm: delmsg + autokick.
//!
//! Tích hợp runtime hiện tại:
//!   - /delmsg tra tin gần đây qua message-cache query, xác minh quyền quản
//!     trị nhóm khi cần, sau đó dùng delete_message cho tin thành viên và
//!     undo_message cho tin do bot gửi.
//!   - /autokick lưu cấu hình trong record JSON của nhóm. Listener chạy
//!     autokick_event_action trên tin đến, bỏ qua bot/admin/QTV hợp lệ,
//!     cảnh cáo theo số lần vi phạm và kick khi đạt ngưỡng cấu hình.
//!   - Cache, xóa tin, cảnh cáo và kick được thực thi ở router/listener;
//!     các hàm trong module này giữ logic quyết định và nội dung phản hồi.
//!
//! Các planner trả về EventStep để tầng tích hợp thực hiện API/store.
//! Những key nhóm chưa có field typed trong ThreadData được giữ nhờ store
//! merge JSON thô, vì vậy không mất khi cập nhật các field đã biết.
//! Câu chữ phản hồi được giữ tương thích với bản JS gốc.
use crate::{CmdCtx, Mention};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

/// Số tin tối đa delmsg xóa 1 lần (JS `MAX_DELETE_COUNT`) — chế độ xóa
/// tin của 1 người cụ thể (`/delmsg <N> @tag`).
pub const MAX_DELETE_COUNT: i64 = 100;
/// Số tin tối đa delmsg xóa 1 lần ở chế độ hàng loạt: `/delmsg <N>` trần
/// (N tin gần nhất trong nhóm, mọi người gửi) và `/delmsg bot` (tin do
/// chính bot gửi). Gộp ý tưởng /dọn vào /delmsg, không tạo lệnh mới.
pub const MAX_BULK_DELETE_COUNT: i64 = 20;
/// Cửa sổ cache delmsg xử lý: 24 giờ (JS `MESSAGE_CACHE_WINDOW_MS`).
pub const MESSAGE_CACHE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// ThreadType.Group của Zalo = 1 (zalo-rs `models::enum::ThreadType`).
pub const GROUP_THREAD_TYPE: i64 = 1;

/// Mục tiêu xóa của /delmsg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelmsgTarget {
    /// Tin của 1 người cụ thể (uid).
    User(String),
    /// N tin gần nhất trong nhóm, mọi người gửi.
    Any,
    /// Tin do chính bot gửi (router điền uid bot lúc thực thi).
    Bot,
}

/// Bước tiếp theo router phải thực hiện cho delmsg / autokick.
#[derive(Debug, Clone)]
pub enum EventStep {
    /// Chỉ gửi text, xong việc.
    Reply(String),
    /// delmsg: xác minh QTV nhóm qua `ZaloBot::get_group_info` rồi gọi
    /// tiếp [`delmsg_on_group_admin`] (`None` khi gọi API lỗi).
    CheckDelmsgGroupAdmin {
        thread_id: String,
        target: DelmsgTarget,
        count: i64,
        caller_uid: String,
    },
    /// delmsg: tra cache tin gần đây rồi xóa từng tin (xem mục 2–3 ở
    /// header). Router đếm deleted/failed rồi format bằng
    /// [`delmsg_result_text`] / [`delmsg_bulk_result_text`] /
    /// [`delmsg_bot_result_text`] theo mục tiêu (rỗng →
    /// [`delmsg_cache_empty_text`]).
    DeleteRecentMessages {
        thread_id: String,
        target: DelmsgTarget,
        count: i64,
    },
    /// autokick: đọc config `auto_kick` hiện tại của thread rồi gọi tiếp
    /// [`autokick_on_config`] (xem mục 4 ở header).
    LoadAutoKickConfig {
        thread_id: String,
        action: AutoKickAction,
    },
    /// autokick: ghi config `auto_kick` mới vào record thread (mức JSON,
    /// key `"auto_kick"`) rồi gửi text.
    SetAutoKickConfigThenReply {
        thread_id: String,
        config: AutoKickConfig,
        text: String,
    },
    /// autokick event (phase sau): cảnh cáo người vi phạm. Router gửi
    /// text ([`autokick_warn_text`]) rồi lưu `violations` mới.
    WarnAutoKickUser {
        thread_id: String,
        uid: String,
        display_name: String,
        word: String,
        warnings: u32,
    },
    /// autokick event (phase sau): kick người vi phạm lần thứ 4. Router
    /// gọi `remove_user_from_group`; thành công thì xóa vi phạm của uid
    /// và gửi [`autokick_kick_text`], lỗi thì giữ 3 lần và gửi
    /// [`autokick_kick_failed_text`].
    KickAutoKickUser {
        thread_id: String,
        uid: String,
        display_name: String,
        word: String,
    },
}

/// Hành động của lệnh autokick — trích từ args, chờ config hiện tại.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoKickAction {
    /// on/off.
    Toggle(bool),
    /// add: thêm các từ (đã lowercase + bỏ rỗng).
    Add(Vec<String>),
    /// del: xoá các từ (giữ nguyên cả chuỗi rỗng như JS — xem
    /// [`parse_del_words`]).
    Del(Vec<String>),
    /// list: chỉ xem, không ghi.
    List,
}

/// Config autokick của 1 nhóm — đúng shape JS `data.auto_kick`
/// `{ enabled, words, violations }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoKickConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub violations: HashMap<String, u32>,
}

impl AutoKickConfig {
    /// Đọc từ JSON `auto_kick` — chịu lỗi như JS `getAutoKick`: thiếu
    /// field → mặc định, `words` không phải mảng → `[]`, `violations`
    /// không phải object → `{}`.
    pub fn from_value(v: &Value) -> Self {
        let enabled = v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(false);
        let words = match v.get("words") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect(),
            _ => Vec::new(),
        };
        let violations = match v.get("violations") {
            Some(Value::Object(m)) => m
                .iter()
                .filter_map(|(k, x)| {
                    let n = x
                        .as_u64()
                        .map(|n| n as u32)
                        .or_else(|| x.as_f64().map(|f| f as u32));
                    n.map(|n| (k.clone(), n))
                })
                .collect(),
            _ => HashMap::new(),
        };
        Self {
            enabled,
            words,
            violations,
        }
    }

    /// Đọc từ JSON thô của thread — JS `getConfig` lấy `record?.data ||
    /// record`, rồi đọc `auto_kick` trong đó.
    pub fn from_thread_json(record: &Value) -> Self {
        let data = record.get("data").unwrap_or(record);
        match data.get("auto_kick") {
            Some(v) => Self::from_value(v),
            None => Self::default(),
        }
    }

    /// Ghi lại thành JSON để router merge vào record thread.
    pub fn to_value(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "words": self.words,
            "violations": self.violations,
        })
    }
}

// ===========================================================================
// delmsg — text (giữ nguyên từng chữ như JS)
// ===========================================================================

/// "Lệnh này chỉ dùng được trong nhóm."
pub fn delmsg_group_only_text() -> String {
    "Lệnh này chỉ dùng được trong nhóm.".to_string()
}

/// Cách dùng khi số lượng tham số số không đúng 1 (JS `reply.error`).
pub fn delmsg_usage_text(prefix: &str) -> String {
    format!(
        "Cách dùng: {prefix}delmsg <N> để xóa N tin gần nhất trong nhóm, {prefix}delmsg <N> @tag để xóa tin của người được tag, hoặc {prefix}delmsg bot để xóa tin do bot gửi."
    )
}

/// "N phải từ 1 đến 100."
pub fn delmsg_range_text() -> String {
    format!("N phải từ 1 đến {MAX_DELETE_COUNT}.")
}

/// "N phải từ 1 đến 20." — chế độ hàng loạt (`/delmsg <N>` trần,
/// `/delmsg bot [N]`).
pub fn delmsg_bulk_range_text() -> String {
    format!("N phải từ 1 đến {MAX_BULK_DELETE_COUNT}.")
}

/// Tag > 1 người, hoặc không tag mà cũng không rõ người gọi.
pub fn delmsg_multi_mention_text() -> String {
    "Chỉ tag tối đa một người; nếu không tag, lệnh sẽ xóa tin của chính bạn.".to_string()
}

/// getGroupInfo lỗi (JS `catch` → log warn rồi báo lỗi này).
pub fn delmsg_group_info_error_text() -> String {
    "Không xác minh được quyền admin nhóm. Vui lòng thử lại.".to_string()
}

/// Không phải admin bot và không phải QTV nhóm.
pub fn delmsg_not_admin_text() -> String {
    "Chỉ admin bot hoặc admin nhóm mới được dùng lệnh này.".to_string()
}

/// Không tìm thấy tin phù hợp trong cache.
pub fn delmsg_cache_empty_text() -> String {
    "Không tìm thấy tin phù hợp trong cache. Zalo không còn cho bot tải lịch sử nhóm; /delmsg chỉ xử lý tin bot đã nhận khi đang chạy, tối đa trong 24 giờ.".to_string()
}

/// Kết quả sau khi xóa: hết lỗi → `reply.success`, có lỗi → `reply.warn`
/// (chỉ khác khung style, text giữ nguyên như dưới).
pub fn delmsg_result_text(deleted: usize, total: usize, failed: usize) -> String {
    if failed == 0 {
        format!("Đã xóa {deleted}/{total} tin nhắn gần nhất của thành viên được chọn.")
    } else {
        format!(
            "Đã xóa {deleted}/{total} tin; {failed} tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        )
    }
}

/// Kết quả chế độ hàng loạt (`/delmsg <N>` trần): phạm vi là cả nhóm.
pub fn delmsg_bulk_result_text(deleted: usize, total: usize, failed: usize) -> String {
    if failed == 0 {
        format!("Đã xóa {deleted}/{total} tin nhắn gần nhất trong nhóm.")
    } else {
        format!(
            "Đã xóa {deleted}/{total} tin trong nhóm; {failed} tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        )
    }
}

/// Kết quả chế độ xóa tin bot (`/delmsg bot`).
pub fn delmsg_bot_result_text(deleted: usize, total: usize, failed: usize) -> String {
    if failed == 0 {
        format!("Đã xóa {deleted}/{total} tin nhắn gần nhất do bot gửi.")
    } else {
        format!(
            "Đã xóa {deleted}/{total} tin do bot gửi; {failed} tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        )
    }
}

// ===========================================================================
// delmsg — plan + quyền
// ===========================================================================

/// Lỗi trích số lượng N từ args.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelmsgCountError {
    /// Không đúng 1 tham số số → báo cách dùng.
    Usage,
    /// Số không an toàn / ngoài 1..=100 → báo khoảng.
    Range,
}

/// Trích N từ args như JS: chỉ giữ tham số khớp `/^\d+$/`, phải đúng 1
/// cái; `Number.isSafeInteger` + 1..=100 (tràn i64 → Range như JS
/// `isSafeInteger` false với số quá lớn).
pub fn delmsg_count_arg(args: &[String]) -> Result<i64, DelmsgCountError> {
    let nums: Vec<&String> = args
        .iter()
        .filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
        .collect();
    if nums.len() != 1 {
        return Err(DelmsgCountError::Usage);
    }
    let n: i64 = nums[0].parse().map_err(|_| DelmsgCountError::Range)?;
    if !(1..=MAX_DELETE_COUNT).contains(&n) {
        return Err(DelmsgCountError::Range);
    }
    Ok(n)
}

/// Trích N cho chế độ hàng loạt (`/delmsg bot [N]`): không có số →
/// mặc định [`MAX_BULK_DELETE_COUNT`]; đúng 1 số → 1..=20; nhiều số →
/// Usage; ngoài khoảng → Range. (Tham số không phải số được bỏ qua
/// như JS chỉ filter `/^\d+$/`.)
pub fn delmsg_bulk_count_arg(args: &[String]) -> Result<i64, DelmsgCountError> {
    let nums: Vec<&String> = args
        .iter()
        .filter(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
        .collect();
    if nums.is_empty() {
        return Ok(MAX_BULK_DELETE_COUNT);
    }
    if nums.len() != 1 {
        return Err(DelmsgCountError::Usage);
    }
    let n: i64 = nums[0].parse().map_err(|_| DelmsgCountError::Range)?;
    if !(1..=MAX_BULK_DELETE_COUNT).contains(&n) {
        return Err(DelmsgCountError::Range);
    }
    Ok(n)
}

/// Xác định mục tiêu xóa như JS `getTargetUid`: 1 mention → uid đó;
/// > 1 mention → None (lỗi); không mention → chính người gọi (rỗng → None).
/// `mentions` đã dedup + lọc sẵn bởi `parse_mentions` (lib.rs).
pub fn resolve_delmsg_target(mentions: &[Mention], caller_uid: &str) -> Option<String> {
    if mentions.len() > 1 {
        return None;
    }
    if mentions.len() == 1 {
        return Some(mentions[0].uid.clone());
    }
    let caller = caller_uid.trim();
    if caller.is_empty() {
        None
    } else {
        Some(caller.to_string())
    }
}

/// Lệnh delmsg: nhóm-only → chế độ + N → mục tiêu → quyền.
/// Admin bot (config `admin_bot`) bỏ qua bước xác minh QTV nhóm như JS.
///   - `/delmsg bot [N]` → xóa tin do chính bot gửi (mặc định 20, tối đa 20).
///   - `/delmsg <N> @tag` → xóa tin của người được tag (tối đa 100 như trước).
///   - `/delmsg <N>` trần → xóa N tin gần nhất trong nhóm, mọi người gửi
///     (tối đa 20/lần — gộp ý tưởng /dọn, không tạo lệnh mới).
/// Cả 3 chế độ đều chỉ admin bot hoặc QTV nhóm mới dùng được; người
/// thường đi qua bước CheckDelmsgGroupAdmin rồi nhận text không quyền.
pub fn delmsg_plan(ctx: &CmdCtx<'_>) -> EventStep {
    if !ctx.is_group {
        return EventStep::Reply(delmsg_group_only_text());
    }
    if ctx
        .args
        .first()
        .map(|a| a.eq_ignore_ascii_case("bot"))
        .unwrap_or(false)
    {
        let count = match delmsg_bulk_count_arg(&ctx.args[1..]) {
            Ok(n) => n,
            Err(DelmsgCountError::Usage) => {
                return EventStep::Reply(delmsg_usage_text(&ctx.config.prefix))
            }
            Err(DelmsgCountError::Range) => return EventStep::Reply(delmsg_bulk_range_text()),
        };
        return delmsg_plan_with_target(ctx, DelmsgTarget::Bot, count);
    }
    let count = match delmsg_count_arg(&ctx.args) {
        Ok(n) => n,
        Err(DelmsgCountError::Usage) => {
            return EventStep::Reply(delmsg_usage_text(&ctx.config.prefix))
        }
        Err(DelmsgCountError::Range) => return EventStep::Reply(delmsg_range_text()),
    };
    if !ctx.mentions.is_empty() {
        let Some(target_uid) = resolve_delmsg_target(&ctx.mentions, ctx.uid_from) else {
            return EventStep::Reply(delmsg_multi_mention_text());
        };
        return delmsg_plan_with_target(ctx, DelmsgTarget::User(target_uid), count);
    }
    if count > MAX_BULK_DELETE_COUNT {
        return EventStep::Reply(delmsg_bulk_range_text());
    }
    delmsg_plan_with_target(ctx, DelmsgTarget::Any, count)
}

/// Chia nhánh quyền chung cho cả 3 chế độ: admin bot đi thẳng xóa,
/// còn lại xác minh QTV nhóm.
fn delmsg_plan_with_target(ctx: &CmdCtx<'_>, target: DelmsgTarget, count: i64) -> EventStep {
    let thread_id = ctx.thread_id.to_string();
    if ctx
        .config
        .admin_bot
        .iter()
        .any(|a| a.as_str() == ctx.uid_from)
    {
        EventStep::DeleteRecentMessages {
            thread_id,
            target,
            count,
        }
    } else {
        EventStep::CheckDelmsgGroupAdmin {
            thread_id,
            target,
            count,
            caller_uid: ctx.uid_from.to_string(),
        }
    }
}

/// Giá trị có phải uid cho trước không (string hoặc số — Zalo trả cả 2 dạng).
fn value_is_uid(v: &Value, uid: &str) -> bool {
    match v {
        Value::String(s) => s == uid,
        Value::Number(n) => n.to_string() == uid,
        _ => false,
    }
}

/// Kiểm tra QTV nhóm từ kết quả `get_group_info` như JS:
/// `creatorId == uid` hoặc `adminIds` chứa uid.
/// Chấp nhận cả key camelCase (`gridInfoMap`, `creatorId`, `adminIds`)
/// lẫn snake_case (`grid_info_map`, `creator_id`, `admin_ids`) vì
/// `ZaloBot::get_group_info` serialize response upstream sang Value.
/// Không tìm thấy object nhóm → false (JS coi như không phải admin;
/// chỉ khi gọi API lỗi mới báo lỗi xác minh — xem `delmsg_on_group_admin`).
pub fn is_group_admin_from_info(info: &Value, thread_id: &str, uid: &str) -> bool {
    let group = info
        .get("gridInfoMap")
        .and_then(|m| m.get(thread_id))
        .or_else(|| info.get("grid_info_map").and_then(|m| m.get(thread_id)))
        .or_else(|| {
            if info.get("creatorId").is_some()
                || info.get("creator_id").is_some()
                || info.get("adminIds").is_some()
                || info.get("admin_ids").is_some()
            {
                Some(info)
            } else {
                None
            }
        });
    let Some(group) = group else {
        return false;
    };
    let creator = group
        .get("creatorId")
        .and_then(|v| v.as_str())
        .or_else(|| group.get("creator_id").and_then(|v| v.as_str()));
    if creator == Some(uid) {
        return true;
    }
    let admins = group.get("adminIds").or_else(|| group.get("admin_ids"));
    if let Some(Value::Array(ids)) = admins {
        return ids.iter().any(|v| value_is_uid(v, uid));
    }
    false
}

/// Tiếp sau bước CheckDelmsgGroupAdmin: `None` = gọi API lỗi →
/// "Không xác minh được quyền admin nhóm"; có info nhưng không phải QTV →
/// "Chỉ admin bot hoặc admin nhóm..."; là QTV → xóa tin.
pub fn delmsg_on_group_admin(
    info: Option<&Value>,
    thread_id: &str,
    target: &DelmsgTarget,
    count: i64,
    caller_uid: &str,
) -> EventStep {
    let Some(info) = info else {
        return EventStep::Reply(delmsg_group_info_error_text());
    };
    if is_group_admin_from_info(info, thread_id, caller_uid) {
        EventStep::DeleteRecentMessages {
            thread_id: thread_id.to_string(),
            target: target.clone(),
            count,
        }
    } else {
        EventStep::Reply(delmsg_not_admin_text())
    }
}

// ===========================================================================
// delmsg — cache: chuẩn hóa timestamp + lọc tin gần đây (thuần, test được)
// ===========================================================================

/// Ép Value thành i64: số, hoặc chuỗi số (JS `Number(...)`).
fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

/// Ép Value thành chuỗi: string giữ nguyên, số → to_string (JS `String(...)`).
fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Số ngày kể từ 1970-01-01 (thuật toán civil-from-days của Howard Hinnant
/// — cùng cách autocmds.rs tính giờ VN, không cần chrono).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse chuỗi ISO 8601 (`Date.parse` của JS, bản rút gọn):
/// `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM[:SS[.sss]]`, zone `Z` / `±HH:MM` /
/// `±HHMM` / `±HH`, hoặc không zone (coi như UTC — JS coi datetime không
/// zone là giờ địa phương, nhưng cache lọc theo cửa sổ 24h nên lệch múi
/// giờ không làm sai kết quả thực tế; ghi rõ ở đây để khỏi bịa).
/// Chuỗi không phải ISO → None.
pub fn parse_iso8601_to_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 10 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut hour, mut minute, mut second, mut millis) = (0i64, 0i64, 0i64, 0i64);
    let mut offset_ms: i64 = 0;
    let mut rest = &s[10..];
    if !rest.is_empty() {
        let sep = rest.as_bytes()[0];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return None;
        }
        rest = &rest[1..];
        if rest.len() < 5 || rest.as_bytes()[2] != b':' {
            return None;
        }
        hour = rest[0..2].parse().ok()?;
        minute = rest[3..5].parse().ok()?;
        if hour > 23 || minute > 59 {
            return None;
        }
        rest = &rest[5..];
        if let Some(r) = rest.strip_prefix(':') {
            if r.len() < 2 {
                return None;
            }
            second = r[0..2].parse().ok()?;
            if second > 59 {
                return None;
            }
            rest = &r[2..];
        }
        if let Some(r) = rest.strip_prefix('.') {
            let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                return None;
            }
            let mut frac = digits.clone();
            while frac.len() < 3 {
                frac.push('0');
            }
            millis = frac[..3].parse().ok()?;
            rest = &r[digits.len()..];
        }
        if !rest.is_empty() {
            if rest == "Z" || rest == "z" {
                offset_ms = 0;
            } else {
                let (sign, r) = match rest.as_bytes()[0] {
                    b'+' => (1i64, &rest[1..]),
                    b'-' => (-1i64, &rest[1..]),
                    _ => return None,
                };
                let (oh, om) = if r.len() == 2 {
                    (r.parse::<i64>().ok()?, 0i64)
                } else if r.len() == 4 {
                    (
                        r[0..2].parse::<i64>().ok()?,
                        r[2..4].parse::<i64>().ok()?,
                    )
                } else if r.len() == 5 && r.as_bytes()[2] == b':' {
                    (
                        r[0..2].parse::<i64>().ok()?,
                        r[3..5].parse::<i64>().ok()?,
                    )
                } else {
                    return None;
                };
                if oh > 23 || om > 59 {
                    return None;
                }
                offset_ms = sign * (oh * 3_600_000 + om * 60_000);
            }
        }
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis - offset_ms)
}

/// Chuẩn hóa timestamp như JS `getTimestampMs` (delmsg.js):
/// số giây (< 1e12) → ×1000, mili-giây → giữ, > 1e14 → ÷1000;
/// không phải số → `Date.parse(timestamp || timestampString)` (bản ISO
/// rút gọn ở trên); parse không được → 0.
pub fn normalize_timestamp_ms(timestamp: Option<&Value>, timestamp_string: Option<&str>) -> i64 {
    if let Some(v) = timestamp {
        let num = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(t) = num.filter(|f| f.is_finite() && *f > 0.0) {
            if t < 1e12 {
                return (t * 1000.0) as i64;
            }
            if t > 1e14 {
                return (t / 1000.0) as i64;
            }
            return t as i64;
        }
        if let Value::String(s) = v {
            if let Some(ms) = parse_iso8601_to_ms(s) {
                return ms;
            }
        }
    }
    match timestamp_string {
        Some(s) if !s.trim().is_empty() => parse_iso8601_to_ms(s).unwrap_or(0),
        _ => 0,
    }
}

/// 1 tin trong cache, đủ field để delmsg lọc + xóa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMessage {
    pub msg_id: String,
    pub cli_msg_id: String,
    pub uid_from: String,
    pub thread_id: String,
    pub timestamp_ms: i64,
    /// `entry.type ?? data.type` — None = không rõ (JS `Number(...)` ra
    /// NaN → không phải nhóm → bị loại ở `get_recent_messages`).
    pub thread_type: Option<i64>,
}

/// Dữ liệu thật của 1 entry cache: `entry.data || entry` (như JS).
fn entry_data<'a>(entry: &'a Value) -> &'a Value {
    entry.get("data").unwrap_or(entry)
}

/// Rút 1 entry cache thành tin nhắn (JS: object `message` trong
/// `getRecentMessages`). Trả None khi thiếu `msgId` hoặc `cliMsgId`
/// (JS loại 2 trường hợp này ở bước lọc).
pub fn cached_message_from_value(entry: &Value) -> Option<CachedMessage> {
    let data = entry_data(entry);
    let msg_id = data.get("msgId").and_then(value_to_string)?;
    let cli_msg_id = data.get("cliMsgId").and_then(value_to_string)?;
    let uid_from = data
        .get("uidFrom")
        .and_then(value_to_string)
        .unwrap_or_default();
    let thread_id = entry
        .get("threadId")
        .and_then(value_to_string)
        .or_else(|| data.get("threadId").and_then(value_to_string))
        .or_else(|| data.get("idTo").and_then(value_to_string))
        .unwrap_or_default();
    let thread_type = entry
        .get("type")
        .and_then(value_to_i64)
        .or_else(|| data.get("type").and_then(value_to_i64));
    let timestamp_ms = normalize_timestamp_ms(
        data.get("timestamp").or_else(|| data.get("ts")),
        data.get("timestampString").and_then(|v| v.as_str()),
    );
    Some(CachedMessage {
        msg_id,
        cli_msg_id,
        uid_from,
        thread_id,
        timestamp_ms,
        thread_type,
    })
}

/// Lọc tin gần nhất của 1 người trong 1 nhóm như JS `getRecentMessages`:
/// đúng thread + type nhóm (1) + đúng người gửi + trong 24h qua +
/// có đủ msgId/cliMsgId; dedup theo cliMsgId (tin sau GHI ĐÈ tin trước,
/// giữ thứ tự xuất hiện lần đầu như JS `Map`); sắp mới → cũ; lấy `count` tin.
pub fn get_recent_messages(
    entries: &[Value],
    thread_id: &str,
    target_uid: &str,
    count: usize,
    now_ms: i64,
) -> Vec<CachedMessage> {
    get_recent_messages_filtered(entries, thread_id, Some(target_uid), count, now_ms)
}

/// Như [`get_recent_messages`] nhưng `target_uid = None` nghĩa là mọi
/// người gửi (chế độ hàng loạt `/delmsg <N>` trần): lọc đúng thread +
/// type nhóm + trong 24h qua, không lọc người gửi.
pub fn get_recent_messages_filtered(
    entries: &[Value],
    thread_id: &str,
    target_uid: Option<&str>,
    count: usize,
    now_ms: i64,
) -> Vec<CachedMessage> {
    let mut by_client: HashMap<String, CachedMessage> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for entry in entries {
        let Some(m) = cached_message_from_value(entry) else {
            continue;
        };
        if m.thread_id != thread_id {
            continue;
        }
        if m.thread_type != Some(GROUP_THREAD_TYPE) {
            continue;
        }
        if let Some(uid) = target_uid {
            if m.uid_from != uid {
                continue;
            }
        }
        if m.timestamp_ms < now_ms - MESSAGE_CACHE_WINDOW_MS || m.timestamp_ms > now_ms {
            continue;
        }
        if !by_client.contains_key(&m.cli_msg_id) {
            order.push(m.cli_msg_id.clone());
        }
        by_client.insert(m.cli_msg_id.clone(), m);
    }
    let mut out: Vec<CachedMessage> = order
        .into_iter()
        .filter_map(|k| by_client.remove(&k))
        .collect();
    out.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms));
    out.truncate(count);
    out
}

/// Thống kê cache-miss như JS `getCacheMissSummary` (chỉ để log/debug):
/// `total={tổng}, group={nhóm}, sender={người gửi}, recent={24h}, withIds={đủ id}`.
pub fn get_cache_miss_summary(
    entries: &[Value],
    thread_id: &str,
    target_uid: &str,
    now_ms: i64,
) -> String {
    get_cache_miss_summary_filtered(entries, thread_id, Some(target_uid), now_ms)
}

/// Như [`get_cache_miss_summary`] nhưng `target_uid = None` nghĩa là mọi
/// người gửi: `sender` lúc đó đếm mọi tin trong nhóm (bằng `group`).
pub fn get_cache_miss_summary_filtered(
    entries: &[Value],
    thread_id: &str,
    target_uid: Option<&str>,
    now_ms: i64,
) -> String {
    let total = entries.len();
    let mut group = 0usize;
    let mut sender = 0usize;
    let mut recent = 0usize;
    let mut with_ids = 0usize;
    for entry in entries {
        let data = entry_data(entry);
        let entry_thread = entry
            .get("threadId")
            .and_then(value_to_string)
            .or_else(|| data.get("threadId").and_then(value_to_string))
            .or_else(|| data.get("idTo").and_then(value_to_string))
            .unwrap_or_default();
        let entry_type = entry
            .get("type")
            .and_then(value_to_i64)
            .or_else(|| data.get("type").and_then(value_to_i64));
        if entry_thread != thread_id || entry_type != Some(GROUP_THREAD_TYPE) {
            continue;
        }
        group += 1;
        let uid_from = data
            .get("uidFrom")
            .and_then(value_to_string)
            .unwrap_or_default();
        if let Some(uid) = target_uid {
            if uid_from != uid {
                continue;
            }
        }
        sender += 1;
        let ts = normalize_timestamp_ms(
            data.get("timestamp").or_else(|| data.get("ts")),
            data.get("timestampString").and_then(|v| v.as_str()),
        );
        if ts < now_ms - MESSAGE_CACHE_WINDOW_MS || ts > now_ms {
            continue;
        }
        recent += 1;
        if data.get("msgId").is_some()
            && !data.get("msgId").unwrap().is_null()
            && data.get("cliMsgId").is_some()
            && !data.get("cliMsgId").unwrap().is_null()
        {
            with_ids += 1;
        }
    }
    format!("total={total}, group={group}, sender={sender}, recent={recent}, withIds={with_ids}")
}

// ===========================================================================
// autokick — text (giữ nguyên từng chữ như JS, gửi thẳng qua sendMessage)
// ===========================================================================

/// Bảng hướng dẫn khi không có action (JS `run` nhánh cuối).
pub fn autokick_help_text(prefix: &str) -> String {
    format!(
        "💮=== [ AUTO KICK ] ===💮\n\
        {prefix}autokick on/off — bật/tắt\n\
        {prefix}autokick add <từ> — thêm từ cấm (nhiều từ cách nhau dấu phẩy)\n\
        {prefix}autokick del <từ> — xoá\n\
        {prefix}autokick list — xem danh sách\n\
        \n\
        Quy tắc: vi phạm lần 1-3 cảnh cáo, vi phạm lần thứ 4 sẽ bị kick."
    )
}

/// "✅ Autokick đã được bật/tắt."
pub fn autokick_toggle_text(enabled: bool) -> String {
    format!(
        "✅ Autokick đã được {}.",
        if enabled { "bật" } else { "tắt" }
    )
}

/// "✅ Đã thêm {n} từ vào danh sách cấm."
pub fn autokick_add_text(added: usize) -> String {
    format!("✅ Đã thêm {added} từ vào danh sách cấm.")
}

/// "⚠️ Vui lòng nhập từ cần thêm."
pub fn autokick_add_empty_text() -> String {
    "⚠️ Vui lòng nhập từ cần thêm.".to_string()
}

/// "✅ Đã xoá {n} từ khỏi danh sách."
pub fn autokick_del_text(removed: usize) -> String {
    format!("✅ Đã xoá {removed} từ khỏi danh sách.")
}

/// "📌 Danh sách từ cấm:\n{...}" — rỗng thì "(trống)".
pub fn autokick_list_text(words: &[String]) -> String {
    let list = if words.is_empty() {
        "(trống)".to_string()
    } else {
        words
            .iter()
            .map(|w| format!(" - {w}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("📌 Danh sách từ cấm:\n{list}")
}

// ===========================================================================
// autokick — plan (chỉ phần lệnh)
// ===========================================================================

/// Tách từ cấm từ phần sau action: join bằng khoảng trắng, split dấu phẩy,
/// trim + lowercase (như JS cả add lẫn del).
fn split_words_arg(rest: &[String]) -> Vec<String> {
    rest.join(" ")
        .split(',')
        .map(|w| w.trim().to_lowercase())
        .collect()
}

/// Từ của `add`: bỏ chuỗi rỗng (JS `.filter(Boolean)`).
pub fn parse_add_words(rest: &[String]) -> Vec<String> {
    split_words_arg(rest)
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect()
}

/// Từ của `del`: JS KHÔNG filter rỗng — `del` không tham số cho ra `[""]`
/// → xoá 0 từ (giữ nguyên hành vi này, đừng "sửa" thành lọc rỗng).
pub fn parse_del_words(rest: &[String]) -> Vec<String> {
    split_words_arg(rest)
}

/// Lệnh autokick: on/off/add/del/list đều cần config hiện tại nên trả bước
/// Load; `add` không có từ thì báo ngay; không có action thì báo hướng dẫn.
pub fn autokick_plan(ctx: &CmdCtx<'_>) -> EventStep {
    let action = ctx
        .args
        .first()
        .map(|a| a.to_lowercase())
        .unwrap_or_default();
    let thread_id = ctx.thread_id.to_string();
    match action.as_str() {
        "on" => EventStep::LoadAutoKickConfig {
            thread_id,
            action: AutoKickAction::Toggle(true),
        },
        "off" => EventStep::LoadAutoKickConfig {
            thread_id,
            action: AutoKickAction::Toggle(false),
        },
        "add" => {
            let words = parse_add_words(&ctx.args[1..]);
            if words.is_empty() {
                return EventStep::Reply(autokick_add_empty_text());
            }
            EventStep::LoadAutoKickConfig {
                thread_id,
                action: AutoKickAction::Add(words),
            }
        }
        "del" => EventStep::LoadAutoKickConfig {
            thread_id,
            action: AutoKickAction::Del(parse_del_words(&ctx.args[1..])),
        },
        "list" => EventStep::LoadAutoKickConfig {
            thread_id,
            action: AutoKickAction::List,
        },
        _ => EventStep::Reply(autokick_help_text(&ctx.config.prefix)),
    }
}

/// Tiếp sau bước LoadAutoKickConfig: tính config mới + text trả lời.
/// `add`/`del` reset `violations` về `{}` như JS (kể cả khi thêm 0 từ);
/// `list` không ghi gì. Thêm từ trùng lặp được đếm đúng như JS
/// (`filter` trên danh sách gốc rồi mới push).
pub fn autokick_on_config(
    mut config: AutoKickConfig,
    action: AutoKickAction,
    thread_id: &str,
) -> EventStep {
    match action {
        AutoKickAction::Toggle(enabled) => {
            config.enabled = enabled;
            let text = autokick_toggle_text(enabled);
            EventStep::SetAutoKickConfigThenReply {
                thread_id: thread_id.to_string(),
                config,
                text,
            }
        }
        AutoKickAction::Add(words) => {
            let added: Vec<String> = words
                .iter()
                .filter(|w| !config.words.contains(*w))
                .cloned()
                .collect();
            let n = added.len();
            config.words.extend(added);
            config.violations.clear();
            EventStep::SetAutoKickConfigThenReply {
                thread_id: thread_id.to_string(),
                config,
                text: autokick_add_text(n),
            }
        }
        AutoKickAction::Del(words) => {
            let removed = words.iter().filter(|w| config.words.contains(*w)).count();
            config.words.retain(|w| !words.contains(w));
            config.violations.clear();
            EventStep::SetAutoKickConfigThenReply {
                thread_id: thread_id.to_string(),
                config,
                text: autokick_del_text(removed),
            }
        }
        AutoKickAction::List => EventStep::Reply(autokick_list_text(&config.words)),
    }
}

// ===========================================================================
// autokick — helper thuần cho pipeline event (phase sau, chưa có handleEvent)
// ===========================================================================

/// Escape ký tự regex như JS `escapeRegExp` (autokick.js):
/// `. * + ? ^ $ { } ( ) | [ ] \` được thêm `\` trước.
pub fn escape_regexp(value: &str) -> String {
    const SPECIAL: [char; 14] = [
        '.', '*', '+', '?', '^', '$', '{', '}', '(', ')', '|', '[', ']', '\\',
    ];
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if SPECIAL.contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Kiểm tra 1 từ có xuất hiện trong nội dung không, đúng luật regex JS
/// `(^|\s)word(\s|$)` (không phân biệt hoa/thường): từ phải đứng ở đầu
/// chuỗi hoặc ngay sau khoảng trắng, và kết thúc ở cuối chuỗi hoặc ngay
/// trước khoảng trắng — dấu câu KHÔNG tính là biên (vd "word!" không khớp
/// "word", "sword" không khớp "word"). Không dùng crate regex (commands
/// không có dep đó) nên quét thủ công theo char.
fn word_occurs(haystack_lower: &str, needle_lower: &str) -> bool {
    let h: Vec<char> = haystack_lower.chars().collect();
    let n: Vec<char> = needle_lower.chars().collect();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    let mut i = 0;
    while i + n.len() <= h.len() {
        if h[i..i + n.len()] == n[..] {
            let before_ok = i == 0 || h[i - 1].is_whitespace();
            let after_ok = i + n.len() == h.len() || h[i + n.len()].is_whitespace();
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Tìm từ cấm đầu tiên khớp nội dung như JS `findMatchingWord`
/// (duyệt theo thứ tự trong danh sách, so không phân biệt hoa/thường).
pub fn find_matching_word(words: &[String], content: &str) -> Option<String> {
    if words.is_empty() || content.is_empty() {
        return None;
    }
    let lower = content.to_lowercase();
    words
        .iter()
        .find(|w| {
            let w = w.trim();
            !w.is_empty() && word_occurs(&lower, &w.to_lowercase())
        })
        .cloned()
}

/// Quyết định của pipeline event cho 1 tin nhắn (thuần, chưa gửi/kick).
/// Pipeline phải kiểm tra TRƯỚC khi gọi (xem [`autokick_exempt`]:
/// tin không phải của bot, người gửi không phải admin/support bot,
/// không phải QTV nhóm — listen.rs tra QTV qua cache `group_info` sau
/// khi tin đã khớp từ cấm, như JS). `violations` trả về là map MỚI sau
/// khi cập nhật: Warn → uid tăng 1; Kick → uid giữ 3 (router xóa uid
/// khỏi map chỉ khi kick thành công, giữ 3 khi kick lỗi — đúng JS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoKickEventAction {
    /// Không khớp / chưa bật / hết từ — bỏ qua im lặng.
    NoAction,
    /// Cảnh cáo lần `warnings` (1..=3).
    Warn {
        word: String,
        warnings: u32,
        violations: HashMap<String, u32>,
    },
    /// Vi phạm lần thứ 4 — kick.
    Kick {
        word: String,
        violations: HashMap<String, u32>,
    },
}

pub fn autokick_event_action(
    config: &AutoKickConfig,
    uid: &str,
    content: &str,
) -> AutoKickEventAction {
    if !config.enabled || config.words.is_empty() {
        return AutoKickEventAction::NoAction;
    }
    let Some(word) = find_matching_word(&config.words, content) else {
        return AutoKickEventAction::NoAction;
    };
    let current = config.violations.get(uid).copied().unwrap_or(0).min(3);
    if current < 3 {
        let mut violations = config.violations.clone();
        violations.insert(uid.to_string(), current + 1);
        AutoKickEventAction::Warn {
            word,
            warnings: current + 1,
            violations,
        }
    } else {
        let mut violations = config.violations.clone();
        violations.insert(uid.to_string(), 3);
        AutoKickEventAction::Kick { word, violations }
    }
}

/// Miễn trừ autokick (JS `handleEvent` autokick.js:133-203): bỏ qua tin
/// của chính bot (`is_self`), admin/support bot (`is_privileged`), hoặc
/// QTV nhóm. `group_admin` là kết quả `getGroupAdminState` (port
/// core/runtime/groupAdmin.js): `Some(true)` = QTV → bỏ qua;
/// `Some(false)` = chắc chắn không phải QTV → xử lý; `None` = không
/// xác minh được → theo JS (`!== false`) cũng bỏ qua: thà bỏ lọt 1 tin
/// vi phạm còn hơn kick nhầm QTV/admin.
pub fn autokick_exempt(is_self: bool, is_privileged: bool, group_admin: Option<bool>) -> bool {
    is_self || is_privileged || group_admin != Some(false)
}

/// Text cảnh cáo: `⚠️ Cảnh cáo {tên}: dùng từ cấm "{từ}" (lần {n}/3). ...`
pub fn autokick_warn_text(display_name: &str, word: &str, warnings: u32) -> String {
    format!(
        "⚠️ Cảnh cáo {display_name}: dùng từ cấm \"{word}\" (lần {warnings}/3). Sau 3 cảnh cáo, vi phạm lần thứ 4 sẽ bị kick!"
    )
}

/// Text sau khi kick thành công.
pub fn autokick_kick_text(display_name: &str, word: &str) -> String {
    format!(
        "🚫 Đã kick {display_name} sau 3 lần cảnh cáo vì tiếp tục dùng từ cấm \"{word}\"."
    )
}

/// Text khi kick lỗi (giữ 3 cảnh cáo, thử lại lần sau).
pub fn autokick_kick_failed_text(display_name: &str, error: &str) -> String {
    format!(
        "⚠️ Không thể kick {display_name}. Đã đủ 3 cảnh cáo; bot sẽ thử lại khi tái phạm. {error}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventFields, Mention};
    use serde_json::json;

    fn ctx_for_test(
        args: Vec<&str>,
        is_group: bool,
        uid_from: &'static str,
        mentions: Vec<Mention>,
        admin_bot: Vec<String>,
    ) -> CmdCtx<'static> {
        let mut cfg = config::Config::default();
        cfg.admin_bot = admin_bot;
        let config = Box::leak(Box::new(cfg));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/eventcmds-test-store.json"),
        }));
        CmdCtx::new(
            "123",
            is_group,
            uid_from,
            args.into_iter().map(|s| s.to_string()).collect(),
            config,
            thread_store,
            None,
            std::time::Instant::now(),
            EventFields {
                mentions,
                quoted: None,
                quoted_uid: None,
                msg_id: None,
                cli_msg_id: None,
            },
        )
    }

    fn mention(uid: &str) -> Mention {
        Mention {
            uid: uid.to_string(),
            name: String::new(),
            pos: 0,
            len: 0,
        }
    }

    fn step_text(step: &EventStep) -> Option<&str> {
        match step {
            EventStep::Reply(t) => Some(t.as_str()),
            _ => None,
        }
    }

    // ── delmsg: count ──

    #[test]
    fn delmsg_count_arg_cac_nhanh() {
        assert_eq!(delmsg_count_arg(&["5".to_string()]), Ok(5));
        assert_eq!(delmsg_count_arg(&["007".to_string()]), Ok(7));
        assert_eq!(delmsg_count_arg(&["100".to_string()]), Ok(100));
        // Tham số khác chen giữa không ảnh hưởng (JS chỉ filter số).
        assert_eq!(
            delmsg_count_arg(&["5".to_string(), "abc".to_string()]),
            Ok(5)
        );
        assert_eq!(
            delmsg_count_arg(&[]),
            Err(DelmsgCountError::Usage)
        );
        assert_eq!(
            delmsg_count_arg(&["abc".to_string()]),
            Err(DelmsgCountError::Usage)
        );
        assert_eq!(
            delmsg_count_arg(&["5".to_string(), "10".to_string()]),
            Err(DelmsgCountError::Usage)
        );
        assert_eq!(
            delmsg_count_arg(&["0".to_string()]),
            Err(DelmsgCountError::Range)
        );
        assert_eq!(
            delmsg_count_arg(&["101".to_string()]),
            Err(DelmsgCountError::Range)
        );
        // Số quá lớn → parse i64 lỗi → Range (JS isSafeInteger false).
        assert_eq!(
            delmsg_count_arg(&["99999999999999999999".to_string()]),
            Err(DelmsgCountError::Range)
        );
        // Số âm không khớp /^\d+$/ → Usage (JS filter loại "-3").
        assert_eq!(
            delmsg_count_arg(&["-3".to_string()]),
            Err(DelmsgCountError::Usage)
        );
    }

    // ── delmsg: mục tiêu + plan + quyền ──

    #[test]
    fn delmsg_target_mention_va_nguoi_goi() {
        assert_eq!(
            resolve_delmsg_target(&[], "111"),
            Some("111".to_string())
        );
        assert_eq!(resolve_delmsg_target(&[], ""), None);
        assert_eq!(resolve_delmsg_target(&[], "   "), None);
        assert_eq!(
            resolve_delmsg_target(&[mention("222")], "111"),
            Some("222".to_string())
        );
        assert_eq!(
            resolve_delmsg_target(&[mention("222"), mention("333")], "111"),
            None
        );
    }

    #[test]
    fn delmsg_plan_khong_phai_nhom_va_sai_tham_so() {
        let ctx = ctx_for_test(vec!["5"], false, "111", vec![], vec![]);
        assert_eq!(
            step_text(&delmsg_plan(&ctx)),
            Some("Lệnh này chỉ dùng được trong nhóm.")
        );
        let ctx = ctx_for_test(vec![], true, "111", vec![], vec![]);
        assert!(step_text(&delmsg_plan(&ctx))
            .unwrap()
            .starts_with("Cách dùng: /delmsg <N>"));
        let ctx = ctx_for_test(vec!["0"], true, "111", vec![], vec![]);
        assert_eq!(
            step_text(&delmsg_plan(&ctx)),
            Some("N phải từ 1 đến 100.")
        );
        let ctx = ctx_for_test(
            vec!["5"],
            true,
            "111",
            vec![mention("222"), mention("333")],
            vec![],
        );
        assert_eq!(
            step_text(&delmsg_plan(&ctx)),
            Some("Chỉ tag tối đa một người; nếu không tag, lệnh sẽ xóa tin của chính bạn.")
        );
    }

    #[test]
    fn delmsg_plan_admin_bot_bo_qua_qtv_nhom() {
        // `/delmsg 5` trần (không tag) → xóa N tin gần nhất trong nhóm.
        let ctx = ctx_for_test(vec!["5"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Any,
                count: 5,
                ..
            }
        ));
        // `/delmsg 3 @tag` → xóa tin của người được tag (tối đa 100).
        let ctx = ctx_for_test(vec!["3"], true, "100", vec![mention("300")], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::User(target_uid),
                count: 3,
                ..
            } if target_uid == "300"
        ));
        // Không phải admin bot → phải xác minh QTV nhóm.
        let ctx = ctx_for_test(vec!["3"], true, "200", vec![mention("300")], vec![]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::CheckDelmsgGroupAdmin {
                target: DelmsgTarget::User(target_uid),
                count: 3,
                caller_uid,
                ..
            } if target_uid == "300" && caller_uid == "200"
        ));
        // `/delmsg 5` trần, không phải admin bot → cũng phải xác minh QTV.
        let ctx = ctx_for_test(vec!["5"], true, "200", vec![], vec![]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::CheckDelmsgGroupAdmin {
                target: DelmsgTarget::Any,
                count: 5,
                caller_uid,
                ..
            } if caller_uid == "200"
        ));
    }

    #[test]
    fn delmsg_plan_bare_n_gioi_han_20() {
        // Trần tối đa 20/lần (gộp /dọn): 20 qua, 21 báo khoảng 1..20.
        let ctx = ctx_for_test(vec!["20"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Any,
                count: 20,
                ..
            }
        ));
        let ctx = ctx_for_test(vec!["21"], true, "100", vec![], vec!["100".to_string()]);
        assert_eq!(step_text(&delmsg_plan(&ctx)), Some("N phải từ 1 đến 20."));
        let ctx = ctx_for_test(vec!["100"], true, "100", vec![], vec!["100".to_string()]);
        assert_eq!(step_text(&delmsg_plan(&ctx)), Some("N phải từ 1 đến 20."));
        // Có tag thì vẫn tối đa 100 như trước.
        let ctx = ctx_for_test(
            vec!["100"],
            true,
            "100",
            vec![mention("300")],
            vec!["100".to_string()],
        );
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::User(target_uid),
                count: 100,
                ..
            } if target_uid == "300"
        ));
    }

    #[test]
    fn delmsg_plan_bot_mode() {
        // `/delmsg bot` → xóa tin do bot gửi, mặc định 20.
        let ctx = ctx_for_test(vec!["bot"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Bot,
                count: 20,
                ..
            }
        ));
        // `/delmsg bot 5` → 5; viết hoa vẫn nhận.
        let ctx = ctx_for_test(vec!["bot", "5"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Bot,
                count: 5,
                ..
            }
        ));
        let ctx = ctx_for_test(vec!["BOT"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Bot,
                count: 20,
                ..
            }
        ));
        // Quá 20 / bằng 0 → báo khoảng hàng loạt.
        for args in [vec!["bot", "21"], vec!["bot", "0"], vec!["bot", "100"]] {
            let ctx = ctx_for_test(args, true, "100", vec![], vec!["100".to_string()]);
            assert_eq!(step_text(&delmsg_plan(&ctx)), Some("N phải từ 1 đến 20."));
        }
        // 2 số → cách dùng; tham số rác không phải số thì bỏ qua như JS.
        let ctx = ctx_for_test(vec!["bot", "5", "6"], true, "100", vec![], vec!["100".to_string()]);
        assert!(step_text(&delmsg_plan(&ctx))
            .unwrap()
            .starts_with("Cách dùng: /delmsg <N>"));
        let ctx = ctx_for_test(vec!["bot", "abc"], true, "100", vec![], vec!["100".to_string()]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Bot,
                count: 20,
                ..
            }
        ));
        // Không phải admin bot → xác minh QTV nhóm rồi mới xóa tin bot.
        let ctx = ctx_for_test(vec!["bot"], true, "200", vec![], vec![]);
        assert!(matches!(
            delmsg_plan(&ctx),
            EventStep::CheckDelmsgGroupAdmin {
                target: DelmsgTarget::Bot,
                count: 20,
                caller_uid,
                ..
            } if caller_uid == "200"
        ));
    }

    #[test]
    fn delmsg_bulk_count_arg_cac_nhanh() {
        assert_eq!(delmsg_bulk_count_arg(&[]), Ok(20));
        assert_eq!(delmsg_bulk_count_arg(&["5".to_string()]), Ok(5));
        assert_eq!(delmsg_bulk_count_arg(&["20".to_string()]), Ok(20));
        assert_eq!(
            delmsg_bulk_count_arg(&["21".to_string()]),
            Err(DelmsgCountError::Range)
        );
        assert_eq!(
            delmsg_bulk_count_arg(&["0".to_string()]),
            Err(DelmsgCountError::Range)
        );
        assert_eq!(
            delmsg_bulk_count_arg(&["5".to_string(), "6".to_string()]),
            Err(DelmsgCountError::Usage)
        );
        // Tham số rác không phải số → mặc định 20.
        assert_eq!(delmsg_bulk_count_arg(&["abc".to_string()]), Ok(20));
    }

    #[test]
    fn delmsg_group_admin_tu_group_info() {
        let info = json!({"gridInfoMap": {"123": {
            "creatorId": "111", "adminIds": ["222", "333"]
        }}});
        assert!(is_group_admin_from_info(&info, "123", "111"));
        assert!(is_group_admin_from_info(&info, "123", "222"));
        assert!(!is_group_admin_from_info(&info, "123", "999"));
        assert!(!is_group_admin_from_info(&info, "456", "111"));
        // snake_case + admin id dạng số.
        let info = json!({"grid_info_map": {"123": {
            "creator_id": "111", "admin_ids": [444]
        }}});
        assert!(is_group_admin_from_info(&info, "123", "444"));
        // Không có object nhóm → false.
        assert!(!is_group_admin_from_info(&json!({}), "123", "111"));

        // on_group_admin: None (lỗi API) → lỗi xác minh.
        let target = DelmsgTarget::User("300".to_string());
        let step = delmsg_on_group_admin(None, "123", &target, 5, "200");
        assert_eq!(
            step_text(&step),
            Some("Không xác minh được quyền admin nhóm. Vui lòng thử lại.")
        );
        // Là QTV → xóa; không phải QTV → lỗi quyền.
        let step = delmsg_on_group_admin(Some(&info), "123", &target, 5, "444");
        assert!(matches!(
            step,
            EventStep::DeleteRecentMessages { count: 5, .. }
        ));
        let step = delmsg_on_group_admin(Some(&info), "123", &target, 5, "999");
        assert_eq!(
            step_text(&step),
            Some("Chỉ admin bot hoặc admin nhóm mới được dùng lệnh này.")
        );
        // Mục tiêu Any/Bot đi qua cùng nhánh quyền, giữ nguyên target.
        let step =
            delmsg_on_group_admin(Some(&info), "123", &DelmsgTarget::Any, 5, "444");
        assert!(matches!(
            step,
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Any,
                count: 5,
                ..
            }
        ));
        let step =
            delmsg_on_group_admin(Some(&info), "123", &DelmsgTarget::Bot, 5, "444");
        assert!(matches!(
            step,
            EventStep::DeleteRecentMessages {
                target: DelmsgTarget::Bot,
                count: 5,
                ..
            }
        ));
    }

    // ── delmsg: timestamp + ISO ──

    #[test]
    fn normalize_timestamp_ms_ba_dang() {
        // mili-giây giữ nguyên.
        assert_eq!(
            normalize_timestamp_ms(Some(&json!(1_700_000_000_000i64)), None),
            1_700_000_000_000
        );
        // giây → ×1000.
        assert_eq!(
            normalize_timestamp_ms(Some(&json!(1_700_000_000i64)), None),
            1_700_000_000_000
        );
        // > 1e14 (micro) → ÷1000.
        assert_eq!(
            normalize_timestamp_ms(Some(&json!(1_700_000_000_000_000i64)), None),
            1_700_000_000_000
        );
        // Số 0 / âm / NaN (chuỗi rác) → Date.parse fallback → 0.
        assert_eq!(normalize_timestamp_ms(Some(&json!(0)), None), 0);
        assert_eq!(normalize_timestamp_ms(Some(&json!("abc")), None), 0);
        assert_eq!(normalize_timestamp_ms(None, None), 0);
    }

    #[test]
    fn parse_iso8601_to_ms_cac_dang() {
        // 2026-11-25 00:00 UTC = 1764028800000.
        assert_eq!(
            parse_iso8601_to_ms("2026-11-25T00:00:00Z"),
            Some(1_795_564_800_000)
        );
        assert_eq!(parse_iso8601_to_ms("2026-11-25"), Some(1_795_564_800_000));
        // +07:00 → trừ 7 giờ.
        assert_eq!(
            parse_iso8601_to_ms("2026-11-25T07:00:00+07:00"),
            Some(1_795_564_800_000)
        );
        // Mili-giây + không zone (coi như UTC).
        assert_eq!(
            parse_iso8601_to_ms("2026-11-25T00:00:00.500"),
            Some(1_795_564_800_500)
        );
        assert_eq!(parse_iso8601_to_ms("2026-13-01"), None);
        assert_eq!(parse_iso8601_to_ms("không phải ngày"), None);
        assert_eq!(parse_iso8601_to_ms(""), None);
        // normalize qua timestampString.
        assert_eq!(
            normalize_timestamp_ms(None, Some("2026-11-25T00:00:00Z")),
            1_795_564_800_000
        );
    }

    // ── delmsg: lọc cache ──

    fn cache_entry(
        cli: &str,
        msg: &str,
        uid: &str,
        thread: &str,
        ts: i64,
        ty: i64,
    ) -> Value {
        json!({
            "threadId": thread,
            "type": ty,
            "data": {
                "msgId": msg, "cliMsgId": cli, "uidFrom": uid,
                "timestamp": ts, "threadId": thread
            }
        })
    }

    #[test]
    fn get_recent_messages_loc_dedup_sap_xep() {
        let now = 1_795_564_800_000i64; // 2026-11-25 00:00 UTC
        let hour = 3_600_000i64;
        let entries = vec![
            cache_entry("c1", "m1", "u1", "t1", now - hour, 1),
            cache_entry("c2", "m2", "u1", "t1", now - 2 * hour, 1),
            // Trùng cliMsgId c1, mới hơn → ghi đè (JS Map.set).
            cache_entry("c1", "m1b", "u1", "t1", now - 30 * 60_000, 1),
            // Sai nhóm / sai người / tin riêng / quá 24h / thiếu id.
            cache_entry("c3", "m3", "u1", "t2", now - hour, 1),
            cache_entry("c4", "m4", "u2", "t1", now - hour, 1),
            cache_entry("c5", "m5", "u1", "t1", now - hour, 0),
            cache_entry("c6", "m6", "u1", "t1", now - 25 * hour, 1),
            json!({"threadId": "t1", "type": 1, "data": {
                "cliMsgId": "c7", "uidFrom": "u1", "timestamp": now - hour
            }}),
        ];
        let out = get_recent_messages(&entries, "t1", "u1", 10, now);
        assert_eq!(out.len(), 2);
        // Mới nhất trước: c1 (30 phút trước, bản ghi đè m1b), rồi c2.
        assert_eq!(out[0].cli_msg_id, "c1");
        assert_eq!(out[0].msg_id, "m1b");
        assert_eq!(out[1].cli_msg_id, "c2");
        // Truncate.
        let out = get_recent_messages(&entries, "t1", "u1", 1, now);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].cli_msg_id, "c1");
        // Tin tương lai (> now) bị loại.
        let future = vec![cache_entry("c8", "m8", "u1", "t1", now + hour, 1)];
        assert!(get_recent_messages(&future, "t1", "u1", 10, now).is_empty());
    }

    #[test]
    fn get_cache_miss_summary_dung_dinh_dang() {
        let now = 1_795_564_800_000i64;
        let hour = 3_600_000i64;
        let entries = vec![
            cache_entry("c1", "m1", "u1", "t1", now - hour, 1),
            cache_entry("c2", "m2", "u2", "t1", now - hour, 1),
            cache_entry("c3", "m3", "u1", "t1", now - 25 * hour, 1),
            cache_entry("c4", "m4", "u1", "t2", now - hour, 1),
            json!({"threadId": "t1", "type": 1, "data": {
                "cliMsgId": "c5", "uidFrom": "u1", "timestamp": now - hour
            }}),
        ];
        assert_eq!(
            get_cache_miss_summary(&entries, "t1", "u1", now),
            "total=5, group=4, sender=3, recent=2, withIds=1"
        );
    }

    #[test]
    fn delmsg_result_text_du_va_thieu() {
        assert_eq!(
            delmsg_result_text(5, 5, 0),
            "Đã xóa 5/5 tin nhắn gần nhất của thành viên được chọn."
        );
        assert_eq!(
            delmsg_result_text(3, 5, 2),
            "Đã xóa 3/5 tin; 2 tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        );
    }

    #[test]
    fn delmsg_bulk_va_bot_result_text() {
        assert_eq!(
            delmsg_bulk_result_text(5, 5, 0),
            "Đã xóa 5/5 tin nhắn gần nhất trong nhóm."
        );
        assert_eq!(
            delmsg_bulk_result_text(3, 5, 2),
            "Đã xóa 3/5 tin trong nhóm; 2 tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        );
        assert_eq!(
            delmsg_bot_result_text(4, 4, 0),
            "Đã xóa 4/4 tin nhắn gần nhất do bot gửi."
        );
        assert_eq!(
            delmsg_bot_result_text(2, 4, 2),
            "Đã xóa 2/4 tin do bot gửi; 2 tin không xóa được. Có thể tài khoản bot chưa đủ quyền quản trị nhóm hoặc tin không còn khả dụng."
        );
    }

    #[test]
    fn get_recent_messages_filtered_moi_nguoi_gui() {
        let now = 1_795_564_800_000i64; // 2026-11-25 00:00 UTC
        let hour = 3_600_000i64;
        let entries = vec![
            cache_entry("c1", "m1", "u1", "t1", now - hour, 1),
            cache_entry("c2", "m2", "u2", "t1", now - 2 * hour, 1),
            cache_entry("c3", "m3", "bot", "t1", now - 30 * 60_000, 1),
            cache_entry("c4", "m4", "u1", "t2", now - hour, 1),
        ];
        // None = mọi người gửi, mới nhất trước: bot (30p), u1 (1h), u2 (2h).
        let out = get_recent_messages_filtered(&entries, "t1", None, 10, now);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].cli_msg_id, "c3");
        assert_eq!(out[1].cli_msg_id, "c1");
        assert_eq!(out[2].cli_msg_id, "c2");
        // Truncate ở chế độ hàng loạt.
        let out = get_recent_messages_filtered(&entries, "t1", None, 2, now);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].cli_msg_id, "c3");
        // Some(uid) = chỉ người đó (đường /delmsg bot sau khi router điền uid).
        let out = get_recent_messages_filtered(&entries, "t1", Some("bot"), 10, now);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].cli_msg_id, "c3");
        let out = get_recent_messages_filtered(&entries, "t1", Some("u1"), 10, now);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].cli_msg_id, "c1");
        // Wrapper cũ giữ nguyên: chỉ đúng người gửi.
        let out = get_recent_messages(&entries, "t1", "u2", 10, now);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].cli_msg_id, "c2");
        // Summary ở chế độ hàng loạt: sender = mọi tin trong nhóm.
        assert_eq!(
            get_cache_miss_summary_filtered(&entries, "t1", None, now),
            "total=4, group=3, sender=3, recent=3, withIds=3"
        );
    }

    // ── autokick: config + plan ──

    #[test]
    fn auto_kick_config_from_value_chiu_loi() {
        let cfg = AutoKickConfig::from_value(&json!({}));
        assert_eq!(cfg, AutoKickConfig::default());
        let cfg = AutoKickConfig::from_value(&json!({
            "enabled": true, "words": ["a", "b"],
            "violations": {"111": 2}
        }));
        assert!(cfg.enabled);
        assert_eq!(cfg.words, vec!["a", "b"]);
        assert_eq!(cfg.violations.get("111"), Some(&2));
        // words không phải mảng → [], enabled vẫn giữ.
        let cfg = AutoKickConfig::from_value(&json!({"enabled": true, "words": "x"}));
        assert!(cfg.enabled);
        assert!(cfg.words.is_empty());
        // Record bọc data.
        let cfg = AutoKickConfig::from_thread_json(&json!({
            "data": {"auto_kick": {"enabled": true, "words": ["x"]}}
        }));
        assert!(cfg.enabled);
        assert_eq!(cfg.words, vec!["x"]);
        // to_value round-trip.
        let v = cfg.to_value();
        assert_eq!(AutoKickConfig::from_value(&v), cfg);
    }

    #[test]
    fn autokick_plan_cac_nhanh() {
        // Không action → hướng dẫn.
        let ctx = ctx_for_test(vec![], true, "100", vec![], vec![]);
        assert!(step_text(&autokick_plan(&ctx))
            .unwrap()
            .starts_with("💮=== [ AUTO KICK ] ===💮"));
        // on/off → Load Toggle.
        let ctx = ctx_for_test(vec!["on"], true, "100", vec![], vec![]);
        assert!(matches!(
            autokick_plan(&ctx),
            EventStep::LoadAutoKickConfig {
                action: AutoKickAction::Toggle(true),
                ..
            }
        ));
        let ctx = ctx_for_test(vec!["OFF"], true, "100", vec![], vec![]);
        assert!(matches!(
            autokick_plan(&ctx),
            EventStep::LoadAutoKickConfig {
                action: AutoKickAction::Toggle(false),
                ..
            }
        ));
        // add không từ → lỗi ngay, không Load.
        let ctx = ctx_for_test(vec!["add"], true, "100", vec![], vec![]);
        assert_eq!(
            step_text(&autokick_plan(&ctx)),
            Some("⚠️ Vui lòng nhập từ cần thêm.")
        );
        // add "a, b ,c" → Load Add [a, b, c].
        let ctx = ctx_for_test(vec!["add", "a,", "b ,c"], true, "100", vec![], vec![]);
        assert!(matches!(
            autokick_plan(&ctx),
            EventStep::LoadAutoKickConfig {
                action: AutoKickAction::Add(ref w),
                ..
            } if w == &vec!["a".to_string(), "b".to_string(), "c".to_string()]
        ));
        // list → Load List.
        let ctx = ctx_for_test(vec!["list"], true, "100", vec![], vec![]);
        assert!(matches!(
            autokick_plan(&ctx),
            EventStep::LoadAutoKickConfig {
                action: AutoKickAction::List,
                ..
            }
        ));
    }

    #[test]
    fn autokick_on_config_toggle_add_del_list() {
        let base = AutoKickConfig {
            enabled: false,
            words: vec!["a".to_string(), "b".to_string()],
            violations: [("111".to_string(), 2)].into_iter().collect(),
        };
        // Toggle on.
        let step = autokick_on_config(base.clone(), AutoKickAction::Toggle(true), "t1");
        match step {
            EventStep::SetAutoKickConfigThenReply { config, text, .. } => {
                assert!(config.enabled);
                assert_eq!(config.words, base.words);
                assert_eq!(text, "✅ Autokick đã được bật.");
            }
            _ => panic!("phải là SetAutoKickConfigThenReply"),
        }
        // Add "b, c, c" — b đã có, c thêm 2 lần như JS (filter trên list gốc).
        let step = autokick_on_config(
            base.clone(),
            AutoKickAction::Add(vec!["b".to_string(), "c".to_string(), "c".to_string()]),
            "t1",
        );
        match step {
            EventStep::SetAutoKickConfigThenReply { config, text, .. } => {
                assert_eq!(config.words, vec!["a", "b", "c", "c"]);
                assert!(config.violations.is_empty());
                assert_eq!(text, "✅ Đã thêm 2 từ vào danh sách cấm.");
            }
            _ => panic!("phải là SetAutoKickConfigThenReply"),
        }
        // Del "a, a, z" — đếm trên list gốc: a khớp 2 lần, z 0 → xoá 2.
        let step = autokick_on_config(
            base.clone(),
            AutoKickAction::Del(vec!["a".to_string(), "a".to_string(), "z".to_string()]),
            "t1",
        );
        match step {
            EventStep::SetAutoKickConfigThenReply { config, text, .. } => {
                assert_eq!(config.words, vec!["b".to_string()]);
                assert!(config.violations.is_empty());
                assert_eq!(text, "✅ Đã xoá 2 từ khỏi danh sách.");
            }
            _ => panic!("phải là SetAutoKickConfigThenReply"),
        }
        // Del không tham số → [""] → xoá 0 (JS không filter rỗng).
        assert_eq!(parse_del_words(&[]), vec!["".to_string()]);
        let step = autokick_on_config(
            base.clone(),
            AutoKickAction::Del(parse_del_words(&[])),
            "t1",
        );
        assert!(matches!(
            step,
            EventStep::SetAutoKickConfigThenReply { text, .. }
            if text == "✅ Đã xoá 0 từ khỏi danh sách."
        ));
        // List rỗng / có từ.
        let step = autokick_on_config(AutoKickConfig::default(), AutoKickAction::List, "t1");
        assert_eq!(
            step_text(&step),
            Some("📌 Danh sách từ cấm:\n(trống)")
        );
        let step = autokick_on_config(base.clone(), AutoKickAction::List, "t1");
        assert_eq!(
            step_text(&step),
            Some("📌 Danh sách từ cấm:\n - a\n - b")
        );
    }

    // ── autokick: khớp từ + vi phạm ──

    #[test]
    fn escape_regexp_dung_bo_ky_tu() {
        assert_eq!(escape_regexp("a.b*c+d?e^f$g{h}i(j)k|l[m]n\\o"), "a\\.b\\*c\\+d\\?e\\^f\\$g\\{h\\}i\\(j\\)k\\|l\\[m\\]n\\\\o");
        assert_eq!(escape_regexp("bình thường"), "bình thường");
    }

    #[test]
    fn find_matching_word_chi_khop_nguyen_tu() {
        let words = vec!["ngu".to_string(), "từ cấm".to_string()];
        assert_eq!(
            find_matching_word(&words, "bạn ngu quá"),
            Some("ngu".to_string())
        );
        // Đầu chuỗi / cuối chuỗi đều khớp.
        assert_eq!(find_matching_word(&words, "ngu"), Some("ngu".to_string()));
        // Không phân biệt hoa/thường.
        assert_eq!(
            find_matching_word(&words, "Bạn NGU quá"),
            Some("ngu".to_string())
        );
        // Dấu câu KHÔNG phải biên: "ngu!" không khớp (JS cần \s hoặc hết).
        assert_eq!(find_matching_word(&words, "ngu!"), None);
        // Từ con trong từ khác không khớp: "người" chứa "ngu" nhưng sau là "ời".
        assert_eq!(find_matching_word(&words, "người tốt"), None);
        // Cụm nhiều từ.
        assert_eq!(
            find_matching_word(&words, "đây là từ cấm đó"),
            Some("từ cấm".to_string())
        );
        assert_eq!(find_matching_word(&words, "không có gì"), None);
        assert_eq!(find_matching_word(&[], "ngu"), None);
    }

    #[test]
    fn autokick_event_action_canh_cao_roi_kick() {
        let mut cfg = AutoKickConfig {
            enabled: true,
            words: vec!["ngu".to_string()],
            violations: HashMap::new(),
        };
        // Không khớp → bỏ qua.
        assert_eq!(
            autokick_event_action(&cfg, "u1", "chào mọi người"),
            AutoKickEventAction::NoAction
        );
        // Lần 1 → Warn 1.
        let a = autokick_event_action(&cfg, "u1", "bạn ngu");
        assert!(matches!(
            a,
            AutoKickEventAction::Warn { warnings: 1, .. }
        ));
        if let AutoKickEventAction::Warn { violations, .. } = a {
            cfg.violations = violations;
        }
        // Lần 2, 3 → Warn 2, 3.
        for expected in [2u32, 3] {
            let a = autokick_event_action(&cfg, "u1", "ngu");
            assert!(matches!(
                a,
                AutoKickEventAction::Warn { warnings, .. } if warnings == expected
            ));
            if let AutoKickEventAction::Warn { violations, .. } = a {
                cfg.violations = violations;
            }
        }
        // Lần 4 → Kick, violations giữ 3.
        let a = autokick_event_action(&cfg, "u1", "ngu");
        assert!(matches!(a, AutoKickEventAction::Kick { .. }));
        if let AutoKickEventAction::Kick { violations, .. } = a {
            assert_eq!(violations.get("u1"), Some(&3));
        }
        // Tắt → bỏ qua dù khớp từ.
        cfg.enabled = false;
        assert_eq!(
            autokick_event_action(&cfg, "u1", "ngu"),
            AutoKickEventAction::NoAction
        );
        // Text cảnh cáo / kick.
        assert_eq!(
            autokick_warn_text("An", "ngu", 2),
            "⚠️ Cảnh cáo An: dùng từ cấm \"ngu\" (lần 2/3). Sau 3 cảnh cáo, vi phạm lần thứ 4 sẽ bị kick!"
        );
        assert_eq!(
            autokick_kick_text("An", "ngu"),
            "🚫 Đã kick An sau 3 lần cảnh cáo vì tiếp tục dùng từ cấm \"ngu\"."
        );
        assert_eq!(
            autokick_kick_failed_text("An", "Zalo từ chối"),
            "⚠️ Không thể kick An. Đã đủ 3 cảnh cáo; bot sẽ thử lại khi tái phạm. Zalo từ chối"
        );
    }

    #[test]
    fn autokick_exempt_mien_tru_bot_admin_qtv() {
        // Tin của chính bot → bỏ qua (kể cả khi chắc chắn không phải QTV).
        assert!(autokick_exempt(true, false, Some(false)));
        // Admin/support bot → bỏ qua.
        assert!(autokick_exempt(false, true, Some(false)));
        // QTV nhóm → bỏ qua.
        assert!(autokick_exempt(false, false, Some(true)));
        // Không xác minh được QTV → theo JS (`!== false`) cũng bỏ qua.
        assert!(autokick_exempt(false, false, None));
        // Thành viên thường, xác minh chắc chắn không phải QTV → xử lý.
        assert!(!autokick_exempt(false, false, Some(false)));
    }

    #[test]
    fn autokick_hai_tin_doc_chung_map_cu_deu_canh_cao_lan_1() {
        // Hồi quy cho race đã sửa ở listen.rs: 2 tin vi phạm liên tiếp
        // mà cùng đọc 1 map violations cũ thì CẢ HAI đều ra Warn 1/3
        // (tin thứ 2 ghi đè tin thứ nhất, đếm không tăng). Vì vậy đường
        // chạy thật phải đọc lại config tươi trong khóa tuần tự theo
        // thread rồi mới quyết định — lúc đó tin thứ 2 thấy violations
        // = 1 và ra Warn 2/3.
        let cfg = AutoKickConfig {
            enabled: true,
            words: vec!["ngu".to_string()],
            violations: HashMap::new(),
        };
        for _ in 0..2 {
            assert!(matches!(
                autokick_event_action(&cfg, "u1", "ngu"),
                AutoKickEventAction::Warn { warnings: 1, .. }
            ));
        }
        // Đọc lại map mới sau tin thứ nhất → tin thứ 2 đếm tuần tự.
        let mut fresh = cfg.clone();
        if let AutoKickEventAction::Warn { violations, .. } =
            autokick_event_action(&cfg, "u1", "ngu")
        {
            fresh.violations = violations;
        }
        assert!(matches!(
            autokick_event_action(&fresh, "u1", "ngu"),
            AutoKickEventAction::Warn { warnings: 2, .. }
        ));
    }
}
