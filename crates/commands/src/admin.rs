//! Nhóm quản trị — port từ plugins/commands/*.js sang hàm Rust in-process.
//!
//! Đã port xong (logic thuần, không spawn binary):
//!   - restart    (alias rs)          — plugins/commands/restart.js
//!   - adduser                        — plugins/commands/adduser.js
//!   - bot                            — plugins/commands/bot.js
//!   - update     (alias up, capnhat) — plugins/commands/update.js
//!   - reloadconfig (alias reset, reboot) — plugins/commands/reloadconfig.js
//!
//! Đã port thêm trong file này (đợt 2):
//!   - command  (alias cmd)       — plugins/commands/cmd.js
//!   - events   (alias event, sk) — plugins/commands/events.js
//!   - admin                          — plugins/commands/admin.js
//!
//! Thiết kế (theo mẫu crates/commands/src/system.rs): các hàm ở đây là
//! logic thuần, chỉ dùng std + serde_json, KHÔNG gọi trực tiếp Zalo API /
//! store / config. Chúng trả về [`AdminStep`] — bước tiếp theo mà router
//! (router, nơi duy nhất chạm API/store/config) phải thực hiện rồi gửi
//! trả lời. Mọi câu trả lời giữ nguyên từng chữ như bản JS (reply.error /
//! info / success của JS chỉ bọc khung style, không đổi nội dung text).
//!
//! Router kiểm tra quyền theo từng mục trong COMMAND_REGISTRY và các
//! điều kiện riêng của lệnh; không áp một role chung cho toàn bộ AdminStep.
//!
//! Tích hợp runtime hiện tại:
//!   - adduser: router tra UID từ số điện thoại khi cần, rồi gọi wrapper
//!     ZaloBot để thêm thành viên vào nhóm.
//!   - bot: ThreadData.bot_enabled được lưu bền; nhóm mới mặc định OFF.
//!     /bot status lấy danh sách nhóm và dựng thẻ trạng thái qua Canvas.
//!   - reloadconfig: router đọc file, xác thực file đọc được rồi thay
//!     config_override đang có hiệu lực cho dispatch.
//!   - update: router ghi data/update-request.json rồi thoát mã 3 để
//!     john-tran-supervisor cập nhật/restart. Chạy binary bot trực tiếp
//!     (không supervisor) thì bot tự spawn updater tách riêng
//!     (`john-tran --jt-self-update`, xem apps/john-tran/src/self_update.rs):
//!     updater sống sau khi bot thoát, git pull + cargo build --release
//!     rồi chạy lại binary mới; kết quả ghi data/update-result.json để
//!     bot mới đọc và báo về đúng nhóm khi khởi động (như đường supervisor).

use store::ThreadData;
use serde_json::{json, Value};

/// Một bước của lệnh admin: text cần gửi + hiệu ứng router phải làm.
/// Thứ tự: router gửi `reply` trước (nếu có), rồi mới làm `effect`,
/// trừ các bước ghi rõ "ghi ... rồi gửi" thì làm hiệu ứng trước.
#[derive(Debug, Clone)]
pub enum AdminStep {
    /// Chỉ gửi text, xong việc.
    Reply(String),
    /// Gửi text rồi thoát process với code cho trước.
    ReplyThenExit { text: String, code: i32 },
    /// Ghi cờ bot_enabled vào ThreadData của nhóm rồi gửi text.
    SetBotEnabledThenReply {
        thread_id: String,
        enabled: bool,
        text: String,
    },
    /// Tra SĐT thành UID qua ZaloApi::find_user rồi gọi tiếp
    /// [`adduser_on_find_user`].
    FindUserByPhone { phone: String },
    /// Gọi ZaloApi::add_user_to_group(uid, thread_id) rồi gọi tiếp
    /// [`adduser_on_add_result`] / [`adduser_on_add_error`].
    AddUserToGroup { uid: String },
    /// Tải lại file config (config::load) rồi gửi text.
    ReloadConfigThenReply { config_path: String, text: String },
    /// Thu thập danh sách nhóm đang bật (ZaloApi::get_all_groups +
    /// danh sách ThreadData + group info) rồi vẽ thẻ Canvas "bot-groups"
    /// bằng [`bot_status_spec`]; nếu thu thập lỗi thì gửi
    /// [`bot_status_error_text`]. Có thể kèm text
    /// [`build_bot_group_key_status`] khi xác minh được quyền QTV.
    RenderBotGroupsCard,
    /// Gửi text ack, ghi file data/update-request.json rồi thoát code 3
    /// để tiến trình giám sát git pull + restart.
    RequestUpdateThenExit { ack_text: String, code: i32 },
    /// Gửi text ack, ghi file data/update-request.json, spawn updater
    /// tách riêng rồi thoát code 0 — đường chạy trực tiếp (không có
    /// tiến trình giám sát): updater (`john-tran --jt-self-update`)
    /// sống sau khi bot thoát, tự git pull + cargo build --release +
    /// chạy lại binary mới, ghi kết quả vào data/update-result.json
    /// để bot mới báo về nhóm khi khởi động.
    RequestDirectUpdateThenExit { ack_text: String, code: i32 },
    /// Ghi cờ sự kiện (event_welcome / event_bye / event_rank /
    /// event_guard) vào ThreadData của nhóm rồi gửi text.
    SetEventFlagThenReply {
        thread_id: String,
        field: EventField,
        enabled: bool,
        text: String,
    },
    /// Ghi cờ event_guard vào ThreadData rồi gửi thẻ thông báo
    /// "Anti-Guard" qua canvas (giống sendAntiToggleNotice của JS).
    /// Router vẽ spec từ [`guard_notice_spec`] (lỗi thì gửi
    /// [`guard_notice_fallback_text`]).
    SetEventFlagThenGuardNotice { thread_id: String, enabled: bool },
    /// Ghi danh sách host guard được phép vào ThreadData rồi gửi text.
    SetEventHostsThenReply {
        thread_id: String,
        hosts: Vec<String>,
        text: String,
    },
    /// Vẽ thẻ Canvas "events" (mode "status") từ spec — router gọi
    /// canvas::render_png(&spec); lỗi thì gửi [`events_status_text`]
    /// (port của statusText trong events.js).
    /// LƯU Ý: canvas chưa có renderer "events" (worker Canvas sẽ
    /// thêm) — hiện tại router sẽ rơi vào text fallback.
    RenderEventsStatusCard { spec: Value },
    /// Vẽ thẻ Canvas "events" (mode "hosts") từ spec — router gọi
    /// canvas::render_png(&spec); lỗi thì gửi text từ
    /// [`events_hosts_text`].
    RenderEventsHostsCard { spec: Value },
    /// Cập nhật mảng admin_bot / support_bot trong file config rồi gửi
    /// thẻ "admin" qua canvas. Router: ghi mảng mới bằng
    /// [`update_config_array_text`] (port y hệt utils/config.js),
    /// reload config, lấy tên hiển thị của `changed` qua getUserInfo
    /// rồi vẽ spec từ [`admin_update_spec`] (lỗi thì gửi
    /// [`admin_update_fallback_text`]).
    UpdateAdminList {
        list: AdminList,
        key: &'static str,
        updated: Vec<String>,
        changed: Vec<String>,
        action: AdminListAction,
    },
    /// Vẽ thẻ "DANH SÁCH QUẢN TRỊ" qua canvas. Router: lấy tên hiển
    /// thị của 2 danh sách qua getUserInfo rồi vẽ spec từ
    /// [`admin_list_spec`] (lỗi thì gửi [`admin_list_fallback_text`]).
    RenderAdminListCard {
        admins: Vec<String>,
        supports: Vec<String>,
    },
    /// Ghi cờ admin_only / support_only / box_only vào ThreadData của
    /// nhóm rồi gửi text (lệnh /admin adminonly|supportonly|boxonly).
    SetThreadBoolThenReply {
        thread_id: String,
        key: &'static str,
        enabled: bool,
        text: String,
    },
    /// Vẽ thẻ hướng dẫn "QUẢN LÝ ADMIN BOT" qua canvas. Router vẽ
    /// spec từ [`admin_help_spec`] (lỗi thì gửi
    /// [`admin_help_fallback_text`]).
    RenderAdminHelpCard { bot_name: String },
}

// ===========================================================================
// restart — plugins/commands/restart.js
// ===========================================================================

pub const RESTART_NAME: &str = "restart";
pub const RESTART_ALIASES: &[&str] = &["rs"];
pub const RESTART_ROLE: u8 = 2;
/// JS restart.js: `process.exit(2)` sau khi gửi tin.
pub const RESTART_EXIT_CODE: i32 = 2;

/// JS: gửi "Tiến hành khởi động lại bot" rồi process.exit(2).
/// Router: gửi text trước, rồi mới exit — ngược lại user không thấy tin.
pub fn restart() -> AdminStep {
    AdminStep::ReplyThenExit {
        text: "Tiến hành khởi động lại bot".to_string(),
        code: RESTART_EXIT_CODE,
    }
}

// ===========================================================================
// adduser — plugins/commands/adduser.js
// ===========================================================================

pub const ADDUSER_NAME: &str = "adduser";
pub const ADDUSER_ROLE: u8 = 2;

/// JS: `!isNaN(targetInput) && length 9..=11` → coi là SĐT.
/// Rust: chỉ nhận chuỗi toàn chữ số (bản JS còn nhận "123456789.5" vì
/// isNaN, nhưng đó là số không phải SĐT — trường hợp biên, bỏ qua).
fn is_phone_like(input: &str) -> bool {
    !input.is_empty()
        && input.chars().all(|c| c.is_ascii_digit())
        && (9..=11).contains(&input.len())
}

/// Bước đầu của /adduser. `is_group` = event.type == Group.
pub fn adduser_start(is_group: bool, args: &[String]) -> AdminStep {
    if !is_group {
        return AdminStep::Reply(
            "Lệnh này chỉ có thể sử dụng trong nhóm thôi nhé!".to_string(),
        );
    }
    let Some(target) = args.first() else {
        return AdminStep::Reply(
            "Bạn cần cung cấp User ID hoặc số điện thoại của người muốn thêm vào nhóm. Ví dụ: /adduser 0000000000000000001 hoặc /adduser 0912345678"
                .to_string(),
        );
    };
    if is_phone_like(target) {
        AdminStep::FindUserByPhone {
            phone: target.clone(),
        }
    } else {
        AdminStep::AddUserToGroup {
            uid: target.clone(),
        }
    }
}

/// Kết quả ZaloApi::find_user: tìm thấy UID → thêm; không thấy → báo.
/// JS kiểm tra `userInfo && userInfo.uid`.
pub fn adduser_on_find_user(phone: &str, found_uid: Option<&str>) -> AdminStep {
    match found_uid {
        Some(uid) => AdminStep::AddUserToGroup {
            uid: uid.to_string(),
        },
        None => AdminStep::Reply(format!(
            "Không tìm thấy tài khoản Zalo nào với số điện thoại \"{phone}\". Vui lòng kiểm tra lại số điện thoại hoặc thử nhập User ID trực tiếp nhé."
        )),
    }
}

/// Lỗi khi find_user: JS phân biệt error.code === 216.
/// `code` là mã lỗi Zalo nếu router trích được, None nếu không rõ.
pub fn adduser_on_find_user_error(code: Option<i64>) -> String {
    let mut msg =
        "Đã xảy ra lỗi khi tìm kiếm người dùng bằng số điện thoại. ".to_string();
    if code == Some(216) {
        msg.push_str(
            "Số điện thoại này có thể không hợp lệ hoặc không liên kết với tài khoản Zalo nào.",
        );
    } else {
        msg.push_str("Vui lòng thử lại sau!");
    }
    msg
}

/// Kết quả ZaloApi::add_user_to_group: error_members rỗng → thành công.
/// JS kiểm tra `response.errorMembers && response.errorMembers.length > 0`.
pub fn adduser_on_add_result(uid: &str, error_members: &[String]) -> String {
    if !error_members.is_empty() {
        format!(
            "Không thể thêm người dùng có ID: {} vào nhóm. Có thể họ đã có trong nhóm hoặc đã chặn bot.",
            error_members.join(", ")
        )
    } else {
        format!("Đã thêm người dùng có ID \"{uid}\" vào nhóm thành công!")
    }
}

/// Lỗi khi add_user_to_group: JS phân biệt code 104 và
/// message chứa "is already in group".
pub fn adduser_on_add_error(code: Option<i64>, message: &str) -> String {
    if code == Some(104) {
        "Bot không có quyền thêm thành viên vào nhóm. Vui lòng kiểm tra lại quyền của bot hoặc thử lại với tài khoản có quyền quản trị."
            .to_string()
    } else if message.contains("is already in group") {
        "Người dùng này đã có trong nhóm rồi.".to_string()
    } else {
        "Đã xảy ra lỗi khi thêm người dùng vào nhóm. Vui lòng thử lại!".to_string()
    }
}

// ===========================================================================
// bot — plugins/commands/bot.js
// ===========================================================================

pub const BOT_NAME: &str = "bot";
pub const BOT_ROLE: u8 = 2;

/// Nhóm mặc định TẮT bot: chỉ bật khi data.bot_enabled === true
/// (JS core/runtime/groupBotState readBotEnabled; native core
/// group_is_enabled nhận đúng boolean này). Chưa có cờ → OFF.
pub fn is_group_bot_enabled(bot_enabled: Option<bool>) -> bool {
    bot_enabled.unwrap_or(false)
}

/// Bật/tắt bot trong nhóm. Router đã đọc ThreadData trước và truyền
/// trạng thái hiện tại vào; cờ mới được ghi qua AdminStep để persist.
pub fn bot_toggle(thread_id: &str, currently_enabled: bool, enable: bool) -> AdminStep {
    if currently_enabled == enable {
        return AdminStep::Reply(if enable {
            "Bot đã được bật trong nhóm này.".to_string()
        } else {
            "Bot đã được tắt trong nhóm này.".to_string()
        });
    }
    AdminStep::SetBotEnabledThenReply {
        thread_id: thread_id.to_string(),
        enabled: enable,
        text: if enable {
            "Đã bật bot trong nhóm này. Các lệnh và sự kiện đã hoạt động trở lại."
                .to_string()
        } else {
            "Đã tắt bot trong nhóm này. Bot sẽ im lặng và bỏ qua lệnh, điều hướng, sự kiện tự động."
                .to_string()
        },
    }
}

/// Điểm vào duy nhất của /bot. `currently_enabled` là cờ bot_enabled
/// hiện tại của nhóm (false nếu chưa có cờ). Action mặc định "status",
/// chuỗi rỗng cũng coi như "status" như JS (`args[0] || "status"`).
pub fn bot_step(
    is_group: bool,
    thread_id: &str,
    args: &[String],
    prefix: &str,
    currently_enabled: bool,
) -> AdminStep {
    if !is_group {
        return AdminStep::Reply("Lệnh này chỉ dùng trong nhóm.".to_string());
    }
    if thread_id.is_empty() {
        return AdminStep::Reply("Không xác định được nhóm hiện tại.".to_string());
    }
    let raw = args
        .first()
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    let action = if raw.is_empty() { "status" } else { raw.as_str() };
    match action {
        "status" => AdminStep::RenderBotGroupsCard,
        "on" => bot_toggle(thread_id, currently_enabled, true),
        "off" => bot_toggle(thread_id, currently_enabled, false),
        _ => AdminStep::Reply(format!("Dùng: {prefix}bot on|off|status")),
    }
}

/// Một nhóm trong danh sách nhóm đang bật (để vẽ thẻ "bot-groups").
#[derive(Debug, Clone, Default)]
pub struct EnabledGroup {
    pub gid: String,
    pub name: String,
    pub avatar: String,
    pub total_member: u64,
}

/// Spec JSON cho thẻ Canvas "bot-groups" — cùng trường như JS gọi
/// renderCanvas("bot-groups", { botName, botAvatar, groups, enabledCount,
/// version }). canvas vẽ spec này thành ảnh; hình giữ nguyên như JS.
pub fn bot_status_spec(
    bot_name: &str,
    bot_avatar: &str,
    version: &str,
    groups: &[EnabledGroup],
) -> Value {
    json!({
        "type": "bot-groups",
        "theme": "Aurora Cyber",
        "botName": bot_name,
        "botAvatar": bot_avatar,
        "groups": groups
            .iter()
            .map(|g| json!({
                "gid": g.gid,
                "name": g.name,
                "avatar": g.avatar,
                "totalMember": g.total_member,
            }))
            .collect::<Vec<_>>(),
        "enabledCount": groups.len(),
        "version": version,
    })
}

/// Câu trả lời text khi không thu thập được danh sách nhóm đang bật —
/// y hệt nhánh catch của JS trong /bot status.
pub fn bot_status_error_text(err: &str) -> String {
    format!("Không thể tạo danh sách nhóm đang bật: {err}")
}

/// Một nhóm trong bảng quyền QTV (port từ bot.js buildBotGroupKeyStatus).
#[derive(Debug, Clone, Default)]
pub struct BotKeyGroup {
    pub gid: String,
    pub name: String,
    /// "owner" = trưởng nhóm, "deputy" = phó nhóm, khác = chưa rõ.
    pub role: String,
}

/// Tóm tắt quyền QTV của tài khoản bot trên các nhóm đã tham gia.
#[derive(Debug, Clone, Default)]
pub struct BotGroupKeySummary {
    pub total_groups: usize,
    pub key_groups: Vec<BotKeyGroup>,
    pub no_key_groups: Vec<BotKeyGroup>,
    pub unknown_groups: Vec<BotKeyGroup>,
    pub owner_count: usize,
    pub deputy_count: usize,
}

/// Port y hệt JS buildBotGroupKeyStatus (bot.js): bảng text quyền QTV.
/// JS liệt kê tối đa 40 nhóm có key, còn lại gom thành "... và N nhóm khác".
pub fn build_bot_group_key_status(summary: &BotGroupKeySummary) -> String {
    let mut lines: Vec<String> = vec![
        "🔑 QUYỀN QTV NHÓM CỦA TÀI KHOẢN BOT".to_string(),
        "━━━━━━━━━━━━━━━━━━━━".to_string(),
        format!("👥 Bot đang tham gia: {} nhóm", summary.total_groups),
        format!(
            "✅ Bot có key (trưởng/phó): {} nhóm",
            summary.key_groups.len()
        ),
        format!("   👑 Trưởng nhóm: {}", summary.owner_count),
        format!("   🛡️ Phó nhóm: {}", summary.deputy_count),
        format!(
            "⚪ Bot chưa có quyền QTV: {} nhóm",
            summary.no_key_groups.len()
        ),
        format!(
            "❔ Chưa xác minh được: {} nhóm",
            summary.unknown_groups.len()
        ),
        "━━━━━━━━━━━━━━━━━━━━".to_string(),
        "DANH SÁCH NHÓM BOT CÓ KEY:".to_string(),
    ];
    if summary.key_groups.is_empty() {
        lines.push("Không có nhóm nào mà bot đang giữ quyền trưởng/phó.".to_string());
    } else {
        let limit = 40;
        for (index, group) in summary.key_groups.iter().take(limit).enumerate() {
            let is_owner = group.role == "owner";
            lines.push(format!(
                "{}. {} {} [{}] · ID: {}",
                index + 1,
                if is_owner { "👑" } else { "🛡️" },
                group.name,
                if is_owner { "TRƯỞNG" } else { "PHÓ NHÓM" },
                group.gid
            ));
        }
        if summary.key_groups.len() > limit {
            lines.push(format!(
                "... và {} nhóm khác.",
                summary.key_groups.len() - limit
            ));
        }
    }
    if !summary.unknown_groups.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "⚠️ Zalo chưa trả đủ thông tin quyền của {} nhóm; các nhóm này không được tính là có key.",
            summary.unknown_groups.len()
        ));
    }
    lines.join("\n")
}

// ===========================================================================
// update — plugins/commands/update.js
// ===========================================================================

pub const UPDATE_NAME: &str = "update";
pub const UPDATE_ALIASES: &[&str] = &["up", "capnhat"];
pub const UPDATE_ROLE: u8 = 2;
/// JS update.js: `process.exit(3)` sau khi gửi yêu cầu cho giám sát.
/// (Khác restart: exit 2. Mô tả tóm tắt "git pull rồi exit 2" là SAI
/// so với JS thật — JS không tự git pull trong bot.)
pub const UPDATE_EXIT_CODE: i32 = 3;
/// Mã thoát của bot khi chạy /update trực tiếp (không supervisor):
/// 0 — bot thoát sạch, updater tách riêng là bên duy nhất chạy lại
/// binary mới (không để wrapper nào hiểu nhầm là crash mà restart
/// trùng binary cũ trong lúc updater đang build).
pub const UPDATE_DIRECT_EXIT_CODE: i32 = 0;
/// Text ack của /update — dùng chung cho cả đường supervisor lẫn
/// đường trực tiếp (giữ nguyên từng chữ như trước).
pub const UPDATE_ACK_TEXT: &str = "🔄 Đã nhận yêu cầu cập nhật JOHNTRAN-RS từ GitHub main. Bot sẽ dừng an toàn, lấy code mới và tự khởi động lại. Dữ liệu đăng nhập và thư mục data được giữ nguyên.";
/// Tên file yêu cầu cập nhật mà giám sát đọc (JS core/runtime/updateReport).
pub const UPDATE_REQUEST_FILE: &str = "data/update-request.json";
/// Cờ dòng lệnh chạy bot ở chế độ updater tách riêng (đường /update
/// trực tiếp, không supervisor): `john-tran --jt-self-update <repo_dir>
/// [-- <argv gốc của bot>]`. Router spawn updater bằng cờ này;
/// main.rs nhận ra cờ thì chạy self_update thay vì login bình thường.
pub const SELF_UPDATE_ARG: &str = "--jt-self-update";

/// Điểm vào duy nhất của /update.
/// - `already_requested`: đã có yêu cầu cập nhật đang xử lý (cờ `requested`
///   của JS — router giữ bằng AtomicBool).
/// - `supervisor_managed`: chạy dưới tiến trình giám sát — JS kiểm tra
///   `UPDATE_SUPERVISOR=1` hoặc `PANEL_CHILD=1` (kèm process.send).
/// - `git_dir_exists`: thư mục bot có `.git` không.
///
/// Trả về bước tiếp theo:
/// - Có supervisor → gửi ack rồi thoát code 3 để giám sát git pull +
///   restart + báo kết quả về nhóm.
/// - Không supervisor nhưng là git clone → gửi ack (cùng text), ghi
///   request rồi spawn updater tách riêng và thoát code 0; updater tự
///   git pull + build + chạy lại bot, kết quả vẫn về đúng nhóm qua
///   data/update-result.json.
/// - Không phải git clone → trả lỗi, không thoát.
pub fn update_start(
    already_requested: bool,
    supervisor_managed: bool,
    git_dir_exists: bool,
) -> AdminStep {
    if already_requested {
        return AdminStep::Reply(
            "Đang có một yêu cầu cập nhật được xử lý.".to_string(),
        );
    }
    if !git_dir_exists {
        return AdminStep::Reply(
            "Thư mục bot chưa phải Git clone. Cần clone JOHNTRAN-RS một lần trước khi dùng /update."
                .to_string(),
        );
    }
    if supervisor_managed {
        return AdminStep::RequestUpdateThenExit {
            ack_text: UPDATE_ACK_TEXT.to_string(),
            code: UPDATE_EXIT_CODE,
        };
    }
    AdminStep::RequestDirectUpdateThenExit {
        ack_text: UPDATE_ACK_TEXT.to_string(),
        code: UPDATE_DIRECT_EXIT_CODE,
    }
}

/// Lỗi khi không gửi được tin ack cập nhật (JS: catch quanh sendMessage đầu).
pub fn update_ack_error_text(err: &str) -> String {
    format!("Không gửi được thông báo cập nhật: {err}")
}

/// Lỗi khi không ghi được file data/update-request.json
/// (JS: catch quanh updateReport.writeUpdateRequest).
pub fn update_write_error_text(err: &str) -> String {
    format!("Không lưu được nơi nhận kết quả cập nhật: {err}")
}

/// Lỗi khi không gửi được yêu cầu tới tiến trình giám sát
/// (JS: callback lỗi của process.send).
pub fn update_send_error_text(err: &str) -> String {
    format!("❌ Không thể gửi yêu cầu cập nhật tới tiến trình giám sát: {err}")
}

/// Lỗi khi không spawn được updater tách riêng ở đường chạy trực tiếp
/// (không supervisor): bot KHÔNG thoát, user gõ /update lại sau khi
/// kiểm tra binary/permissions.
pub fn update_direct_spawn_error_text(err: &str) -> String {
    format!("❌ Không khởi động được updater để cập nhật: {err}. Bot vẫn đang chạy, hãy gõ /update lại sau.")
}

// ===========================================================================
// reloadconfig — plugins/commands/reloadconfig.js
// ===========================================================================

pub const RELOADCONFIG_NAME: &str = "reloadconfig";
pub const RELOADCONFIG_ALIASES: &[&str] = &["reset", "reboot"];
pub const RELOADCONFIG_ROLE: u8 = 2;

/// JS: `reloadConfig()` (đọc lại config.toml vào global.config +
/// global.users) rồi gửi "Tải lại config thành công".
/// Router: gọi config::load(config_path), swap config đang dùng,
/// rồi gửi text. Lưu ý: config::load hiện không bao giờ lỗi (đọc lỗi
/// thì trả defaults) trong khi JS load lỗi sẽ process.exit(1) — router
/// worker quyết định có cần validate file trước khi swap không.
pub fn reloadconfig(config_path: &str) -> AdminStep {
    AdminStep::ReloadConfigThenReply {
        config_path: config_path.to_string(),
        text: "Tải lại config thành công".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_tra_loi_roi_thoat_2() {
        match restart() {
            AdminStep::ReplyThenExit { text, code } => {
                assert_eq!(text, "Tiến hành khởi động lại bot");
                assert_eq!(code, 2);
            }
            other => panic!("restart sai bước: {other:?}"),
        }
    }

    #[test]
    fn adduser_chan_chat_rieng_va_thieu_doi_so() {
        match adduser_start(false, &["123".to_string()]) {
            AdminStep::Reply(t) => {
                assert_eq!(t, "Lệnh này chỉ có thể sử dụng trong nhóm thôi nhé!")
            }
            other => panic!("sai bước: {other:?}"),
        }
        match adduser_start(true, &[]) {
            AdminStep::Reply(t) => assert!(t.starts_with("Bạn cần cung cấp User ID")),
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn adduser_sdt_thi_tim_uid_con_uid_thi_them_thang() {
        assert!(is_phone_like("0912345678"));
        assert!(is_phone_like("84123456789"));
        assert!(!is_phone_like("0000000000000000001")); // UID dài → không phải SĐT
        assert!(!is_phone_like("abc123"));
        match adduser_start(true, &["0912345678".to_string()]) {
            AdminStep::FindUserByPhone { phone } => assert_eq!(phone, "0912345678"),
            other => panic!("sai bước: {other:?}"),
        }
        match adduser_start(true, &["0000000000000000001".to_string()]) {
            AdminStep::AddUserToGroup { uid } => assert_eq!(uid, "0000000000000000001"),
            other => panic!("sai bước: {other:?}"),
        }
        match adduser_on_find_user("0912345678", Some("123")) {
            AdminStep::AddUserToGroup { uid } => assert_eq!(uid, "123"),
            other => panic!("sai bước: {other:?}"),
        }
        match adduser_on_find_user("0912345678", None) {
            AdminStep::Reply(t) => assert!(t.contains("Không tìm thấy tài khoản Zalo")),
            other => panic!("sai bước: {other:?}"),
        }
        assert!(adduser_on_find_user_error(Some(216)).contains("không hợp lệ"));
        assert!(adduser_on_find_user_error(None).contains("thử lại sau"));
        assert_eq!(
            adduser_on_add_result("123", &[]),
            "Đã thêm người dùng có ID \"123\" vào nhóm thành công!"
        );
        assert!(adduser_on_add_result("123", &["456".to_string()])
            .contains("Không thể thêm người dùng có ID: 456"));
        assert!(adduser_on_add_error(Some(104), "").contains("không có quyền thêm"));
        assert_eq!(
            adduser_on_add_error(None, "user is already in group"),
            "Người dùng này đã có trong nhóm rồi."
        );
    }

    #[test]
    fn bot_chi_trong_nhom_va_dung_usage() {
        match bot_step(false, "1", &[], "/", false) {
            AdminStep::Reply(t) => assert_eq!(t, "Lệnh này chỉ dùng trong nhóm."),
            other => panic!("sai bước: {other:?}"),
        }
        match bot_step(true, "", &[], "/", false) {
            AdminStep::Reply(t) => assert_eq!(t, "Không xác định được nhóm hiện tại."),
            other => panic!("sai bước: {other:?}"),
        }
        match bot_step(true, "1", &["xyz".to_string()], "/", false) {
            AdminStep::Reply(t) => assert_eq!(t, "Dùng: /bot on|off|status"),
            other => panic!("sai bước: {other:?}"),
        }
        // Không args → status → vẽ thẻ nhóm.
        match bot_step(true, "1", &[], "/", false) {
            AdminStep::RenderBotGroupsCard => {}
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn bot_bat_tat_dung_trang_thai_hien_tai() {
        // Đang tắt + /bot off → báo đã tắt (không ghi gì).
        match bot_toggle("1", false, false) {
            AdminStep::Reply(t) => assert_eq!(t, "Bot đã được tắt trong nhóm này."),
            other => panic!("sai bước: {other:?}"),
        }
        // Đang tắt + /bot on → ghi cờ true rồi báo thành công.
        match bot_toggle("1", false, true) {
            AdminStep::SetBotEnabledThenReply {
                thread_id,
                enabled,
                text,
            } => {
                assert_eq!(thread_id, "1");
                assert!(enabled);
                assert!(text.starts_with("Đã bật bot trong nhóm này."));
            }
            other => panic!("sai bước: {other:?}"),
        }
        assert!(!is_group_bot_enabled(None)); // chưa có cờ → OFF như JS
        assert!(is_group_bot_enabled(Some(true)));
        assert!(!is_group_bot_enabled(Some(false)));
    }

    #[test]
    fn bot_key_status_giong_js() {
        let summary = BotGroupKeySummary {
            total_groups: 3,
            key_groups: vec![BotKeyGroup {
                gid: "1".to_string(),
                name: "Nhóm A".to_string(),
                role: "owner".to_string(),
            }],
            no_key_groups: vec![BotKeyGroup {
                gid: "2".to_string(),
                name: "Nhóm B".to_string(),
                role: "member".to_string(),
            }],
            unknown_groups: vec![BotKeyGroup {
                gid: "3".to_string(),
                name: "Nhóm C".to_string(),
                role: "unknown".to_string(),
            }],
            owner_count: 1,
            deputy_count: 0,
        };
        let text = build_bot_group_key_status(&summary);
        assert!(text.contains("Bot đang tham gia: 3 nhóm"));
        assert!(text.contains("1. 👑 Nhóm A [TRƯỞNG] · ID: 1"));
        assert!(text.contains("Chưa xác minh được: 1 nhóm"));
        assert!(text.contains("Zalo chưa trả đủ thông tin quyền của 1 nhóm"));
    }

    #[test]
    fn update_guard_dung_thu_tu_js() {
        // Đang xử lý → báo bận, không kiểm tra tiếp.
        match update_start(true, false, false) {
            AdminStep::Reply(t) => {
                assert_eq!(t, "Đang có một yêu cầu cập nhật được xử lý.")
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Không có giám sát nhưng là git clone → đường trực tiếp:
        // ack cùng text, spawn updater tách riêng rồi thoát code 0
        // (không còn trả lỗi "Không tìm thấy tiến trình giám sát").
        match update_start(false, false, true) {
            AdminStep::RequestDirectUpdateThenExit { ack_text, code } => {
                assert!(ack_text.starts_with('🔄'));
                assert_eq!(code, 0);
                assert_eq!(code, UPDATE_DIRECT_EXIT_CODE);
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Không có giám sát và không phải git clone → lỗi git.
        match update_start(false, false, false) {
            AdminStep::Reply(t) => assert!(t.contains("chưa phải Git clone")),
            other => panic!("sai bước: {other:?}"),
        }
        // Có giám sát nhưng không phải git clone → lỗi git.
        match update_start(false, true, false) {
            AdminStep::Reply(t) => assert!(t.contains("chưa phải Git clone")),
            other => panic!("sai bước: {other:?}"),
        }
        // Đủ điều kiện → ack rồi thoát code 3 (không phải 2 như mô tả tóm tắt).
        match update_start(false, true, true) {
            AdminStep::RequestUpdateThenExit { ack_text, code } => {
                assert!(ack_text.starts_with('🔄'));
                assert_eq!(code, 3);
            }
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn update_ack_giong_nhau_ca_hai_duong() {
        // Supervisor (exit 3) và trực tiếp (exit 0) dùng chung 1 text ack.
        let sup = match update_start(false, true, true) {
            AdminStep::RequestUpdateThenExit { ack_text, code } => {
                assert_eq!(code, UPDATE_EXIT_CODE);
                ack_text
            }
            other => panic!("sai bước: {other:?}"),
        };
        let direct = match update_start(false, false, true) {
            AdminStep::RequestDirectUpdateThenExit { ack_text, code } => {
                assert_eq!(code, UPDATE_DIRECT_EXIT_CODE);
                ack_text
            }
            other => panic!("sai bước: {other:?}"),
        };
        assert_eq!(sup, direct);
        assert_eq!(sup, UPDATE_ACK_TEXT);
    }

    #[test]
    fn reloadconfig_tra_dung_text() {
        match reloadconfig("config.toml") {
            AdminStep::ReloadConfigThenReply { config_path, text } => {
                assert_eq!(config_path, "config.toml");
                assert_eq!(text, "Tải lại config thành công");
            }
            other => panic!("sai bước: {other:?}"),
        }
    }
}
/// Metadata của 1 lệnh — trích từ `config` của file JS gốc
/// trong `plugins/commands/*.js` (kèm 2 lệnh đặc biệt: `scl` từ
/// `createMusicCommand`, `stk` từ `core/stk/command`). Dùng cho
/// lệnh /cmd (list/folders/info): router không cần giữ registry
/// riêng — mọi thông tin hiển thị lấy từ đây, khớp 100% bản JS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMeta {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub version: &'static str,
    pub role: u8,
    pub category: &'static str,
    pub description: &'static str,
    pub usage: &'static str,
}

/// Toàn bộ 83 lệnh của bot, sắp theo tên (a→z).
pub static COMMAND_REGISTRY: &[CommandMeta] = &[
    CommandMeta {
        name: "adc",
        aliases: &["getcode", "upcode"],
        version: "2.0.0",
        role: 2,
        category: "Hệ Thống",
        description: "Áp dụng code hoặc tải code lên",
        usage: "adc [reply hoặc tên file]",
    },
    CommandMeta {
        name: "adduser",
        aliases: &[],
        version: "1.0.0",
        role: 2,
        category: "Nhóm",
        description: "Thêm người dùng vào nhóm bằng User ID hoặc số điện thoại.",
        usage: "adduser <userId_hoac_sdt>",
    },
    CommandMeta {
        name: "admin",
        aliases: &[],
        version: "3.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Quản lý admin và support của bot bằng ID hoặc tag.",
        usage: "admin <add|rm|sp|rmsp|list> [@tag/ID] (có thể tag nhiều người, nhập nhiều uid cách nhau dấu cách hoặc ,)",
    },
    CommandMeta {
        name: "afk",
        aliases: &[],
        version: "1.0.0",
        role: 2,
        category: "Tiện ích",
        description: "Báo vắng mặt (chỉ admin bot); ai tag admin sẽ thấy thẻ AFK",
        usage: "afk [lý do] | afk off",
    },
    CommandMeta {
        name: "anti",
        aliases: &[],
        version: "1.1.7",
        role: 0,
        category: "Anti",
        description: "Bật/tắt các chế độ Anti của nhóm",
        usage: "anti [link|undo|spam] [on|off]",
    },
    CommandMeta {
        name: "anticard",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi danh thiếp",
        usage: "anticard [on/off]",
    },
    CommandMeta {
        name: "antidoodle",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi nét vẽ doodle",
        usage: "antidoodle [on/off]",
    },
    CommandMeta {
        name: "antifile",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi tập tin đính kèm",
        usage: "antifile [on/off]",
    },
    CommandMeta {
        name: "antigif",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi ảnh động GIF",
        usage: "antigif [on/off]",
    },
    CommandMeta {
        name: "antiinvite",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn link mời nhóm Zalo",
        usage: "antiinvite [on/off]",
    },
    CommandMeta {
        name: "antijoin",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chống spam tham gia nhóm",
        usage: "antijoin [on/off]",
    },
    CommandMeta {
        name: "antilink",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn mọi URL được gửi trong nhóm",
        usage: "antilink [on/off]",
    },
    CommandMeta {
        name: "antilocation",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn chia sẻ vị trí",
        usage: "antilocation [on/off]",
    },
    CommandMeta {
        name: "antinude",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "AI quét ảnh vi phạm; cảnh cáo 3 lần rồi kick khi tái phạm",
        usage: "antinude [on/off]",
    },
    CommandMeta {
        name: "antiother",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn payload lỗi/không xác định",
        usage: "antiother [on/off]",
    },
    CommandMeta {
        name: "antiphoto",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi hình ảnh",
        usage: "antiphoto [on/off]",
    },
    CommandMeta {
        name: "antiqr",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn mã QR được nhận diện",
        usage: "antiqr [on/off]",
    },
    CommandMeta {
        name: "antireaction",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chống spam reaction",
        usage: "antireaction [on/off]",
    },
    CommandMeta {
        name: "antirecall",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Lưu và khôi phục nội dung tin nhắn khi thành viên thu hồi; xem lại tin đã thu hồi bằng /antirecall xem [số]",
        usage: "antirecall [on/off|xem [số]]",
    },
    CommandMeta {
        name: "antisex",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "AI kiểm duyệt ảnh nhạy cảm 18+",
        usage: "antisex [on/off]",
    },
    CommandMeta {
        name: "antispam",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn spam tin nhắn liên tục",
        usage: "antispam [on/off]",
    },
    CommandMeta {
        name: "antistk",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi sticker",
        usage: "antistk [on/off]",
    },
    CommandMeta {
        name: "antistklag",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chống dội bom sticker",
        usage: "antistklag [on/off]",
    },
    CommandMeta {
        name: "antitaghide",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn mention ẩn",
        usage: "antitaghide [on/off]",
    },
    CommandMeta {
        name: "antivideo",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn gửi video",
        usage: "antivideo [on/off]",
    },
    CommandMeta {
        name: "antivoice",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn tin nhắn thoại",
        usage: "antivoice [on/off]",
    },
    CommandMeta {
        name: "antiword",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Anti",
        description: "Chặn từ ngữ bị cấm",
        usage: "antiword [on/off]",
    },
    CommandMeta {
        name: "ask",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "AI",
        description: "Chat với AI (GPT + Gemini đua song song, model nhanh nhất trả lời)",
        usage: "ask <câu hỏi>",
    },
    CommandMeta {
        name: "autodown",
        aliases: &["autodl"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Tự động tải media từ link trong nhóm",
        usage: "autodown on|off|status",
    },
    CommandMeta {
        name: "autokick",
        aliases: &["kick", "tucam"],
        version: "2.0.0",
        role: 1,
        category: "Nhóm",
        description: "Tự động cảnh báo/kick thành viên dùng từ cấm",
        usage: "autokick [on|off|add|del|list]",
    },
    CommandMeta {
        name: "autosend",
        aliases: &[],
        version: "2.0.0",
        role: 1,
        category: "Tiện ích",
        description: "Tự động gửi tin nhắn 1 tiếng/lần cho nhóm đã bật",
        usage: "autosend [on|off|status|test]",
    },
    CommandMeta {
        name: "bot",
        aliases: &[],
        version: "1.1.0",
        role: 2,
        category: "Hệ thống",
        description: "Bật/tắt bot theo nhóm và xem danh sách nhóm đang bật",
        usage: "bot on|off|status",
    },
    CommandMeta {
        name: "card",
        aliases: &["cardinfo", "userinfo", "info"],
        version: "3.2.0",
        role: 0,
        category: "Tiện ích",
        description: "Thẻ hồ sơ người dùng (layout Kenne400k)",
        usage: "card (reply) | card <uid> | card box",
    },
    CommandMeta {
        name: "caro",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Game",
        description: "Cờ Caro 16x16: đấu AI hoặc PvP",
        usage: "caro [solo|pvp|join|bxh|reset|on|off|help]",
    },
    CommandMeta {
        name: "chumo",
        aliases: &["chữmờ"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Gửi tin chữ mờ (thẻ che nội dung, xem bằng /mở)",
        usage: "chữmờ <nội dung>",
    },
    CommandMeta {
        name: "command",
        aliases: &["cmd"],
        version: "2.0.0",
        role: 2,
        category: "MyBot",
        description: "Quản lý lệnh theo cấu trúc menu mới",
        usage: "cmd <list|folders|info> (load/reload/unload → /update)",
    },
    CommandMeta {
        name: "delmsg",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Nhóm",
        description: "Xóa các tin nhắn gần nhất trong nhóm (của một thành viên, hoặc tin do bot gửi)",
        usage: "delmsg <N> [@tag] | delmsg bot [N]",
    },
    CommandMeta {
        name: "doatxa",
        aliases: &["đoạtxá"],
        version: "1.0.0",
        role: 0,
        category: "Hành động",
        description: "Đoạt xá người được tag — hoán đổi xưng hô trong 1 giờ",
        usage: "đoạtxá [@tag]",
    },
    CommandMeta {
        name: "events",
        aliases: &["event", "sk"],
        version: "2.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Bật/tắt sự kiện tự động của bot",
        usage: "events [tên] on|off | events guard allow <host>",
    },
    CommandMeta {
        name: "get",
        aliases: &["getdis"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Lấy khung Discord mới từ web Dis / tạo mã QR",
        usage: "get dis [số_lượng] | get qr <chữ/link>",
    },
    CommandMeta {
        name: "getavt",
        aliases: &["avt", "avatar"],
        version: "4.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Lấy ảnh đại diện người dùng",
        usage: "getavt id [uid] | getavt link [link] | getavt user",
    },
    CommandMeta {
        name: "getlink",
        aliases: &["link", "gl"],
        version: "4.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Lấy link từ tin nhắn được reply",
        usage: "getlink (reply tin)",
    },
    CommandMeta {
        name: "getvd",
        aliases: &["vd", "getvideo"],
        version: "4.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Reply video để gửi lại bản gốc",
        usage: "getvd (reply video)",
    },
    CommandMeta {
        name: "getvoice",
        aliases: &["gvo", "voice"],
        version: "4.1.0",
        role: 0,
        category: "Tiện ích",
        description: "Trích xuất audio từ video reply và gửi voice",
        usage: "getvoice (reply video)",
    },
    CommandMeta {
        name: "giagiaitan",
        aliases: &["giảgiảitán"],
        version: "1.0.0",
        role: 0,
        category: "Giải trí",
        description: "Giả giải tán nhóm (đùa) — gửi thẻ giải tán rồi thẻ đùa thôi, không giải tán thật",
        usage: "giảgiảitán",
    },
    CommandMeta {
        name: "gif",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Giải trí",
        description: "Tìm ảnh động GIF theo từ khóa, trả thẻ Canvas GIF động",
        usage: "gif <từ khóa>",
    },
    CommandMeta {
        name: "girl",
        aliases: &["gai"],
        version: "1.0.5",
        role: 0,
        category: "Giải trí",
        description: "Xem ảnh ngẫu nhiên",
        usage: "girl",
    },
    CommandMeta {
        name: "giảadmin",
        aliases: &["giaadmin"],
        version: "1.0.0",
        role: 0,
        category: "Hành động",
        description: "Gắn huy hiệu Quản trị viên GIẢ (chỉ hiển thị, không có quyền thật) cho người được tag, trong 1 giờ",
        usage: "giảadmin [@tag] | giảadmin off",
    },
    CommandMeta {
        name: "hon",
        aliases: &["kiss", "hôn"],
        version: "1.0.0",
        role: 0,
        category: "Hành động",
        description: "Hôn người bạn tag",
        usage: "hôn [@tag]",
    },
    CommandMeta {
        name: "id",
        aliases: &["uid"],
        version: "2.1.0",
        role: 0,
        category: "Tiện ích",
        description: "Lấy userId của người dùng, hoặc ID của nhóm chat.",
        usage: "id | id [số điện thoại] | id box | id @user",
    },
    CommandMeta {
        name: "infofb",
        aliases: &["fbinfo", "fb"],
        version: "2.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Thông tin người dùng Facebook",
        usage: "infofb <username | uid | link>",
    },
    CommandMeta {
        name: "jobs",
        aliases: &["queue", "jobstatus"],
        version: "2.0.0",
        role: 1,
        category: "Hệ thống",
        description: "Theo dõi queue và worker bằng Canvas",
        usage: "jobs",
    },
    CommandMeta {
        name: "kickảo",
        aliases: &["kickao"],
        version: "1.0.0",
        role: 0,
        category: "Hành động",
        description: "Kick đùa thành viên khỏi nhóm rồi tự mời lại (chỉ là đùa, không kick thật)",
        usage: "kickảo @người",
    },
    CommandMeta {
        name: "lyric",
        aliases: &["loibaihat", "lrc"],
        version: "2.1.0",
        role: 0,
        category: "Nhạc",
        description: "Xem lời bài hát",
        usage: "lyric <tên bài hát> (không nhập = lấy bài SoundCloud vừa tìm)",
    },
    CommandMeta {
        name: "meme",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Giải trí",
        description: "Xem ảnh meme ngẫu nhiên, trả thẻ Canvas",
        usage: "meme",
    },
    CommandMeta {
        name: "menu",
        aliases: &["help"],
        version: "5.4.0",
        role: 0,
        category: "Tiện ích",
        description: "Hiển thị danh mục chức năng dạng Card",
        usage: "",
    },
    CommandMeta {
        name: "mo",
        aliases: &["mở"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Mở tin chữ mờ (gõ mã hoặc reply tin chữ mờ)",
        usage: "mở <mã> | mở (reply tin chữ mờ)",
    },
    CommandMeta {
        name: "mybank",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Hiện mã QR ngân hàng để chuyển khoản",
        usage: "mybank",
    },
    CommandMeta {
        name: "add",
        aliases: &["addtheme"],
        version: "1.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Thêm dữ liệu cho bot (từ cấm, theme, GIF...)",
        usage: "add theme <tên> | add word <từ> | add gif <url>",
    },
    CommandMeta {
        name: "noi",
        aliases: &["tts", "doc"],
        version: "2.0.0",
        role: 0,
        category: "AI",
        description: "Bot đọc văn bản thành giọng nói",
        usage: "noi <văn bản>",
    },
    CommandMeta {
        name: "noitu",
        aliases: &["nt"],
        version: "1.0.0",
        role: 0,
        category: "Game",
        description: "Game nối từ theo lượt trong nhóm",
        usage: "nt [go|classic|gc|q|room|bxh|check|words|on|off|reset]",
    },
    CommandMeta {
        name: "pin",
        aliases: &["pinterest"],
        version: "1.0.0",
        role: 0,
        category: "Giải trí",
        description: "Tìm ảnh trên Pinterest theo từ khóa, trả thẻ Canvas",
        usage: "pin <từ khóa>",
    },
    CommandMeta {
        name: "reloadconfig",
        aliases: &["reset", "reboot"],
        version: "1.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Tải lại config",
        usage: "reloadconfig",
    },
    CommandMeta {
        name: "restart",
        aliases: &["rs"],
        version: "1.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Khởi động lại bot",
        usage: "restart",
    },
    CommandMeta {
        name: "sam",
        aliases: &["saml", "samloc"],
        version: "1.0.0",
        role: 0,
        category: "Game",
        description: "Sâm Lốc 2–4 người, 10 lá mỗi người, báo Sâm và lủng Sâm",
        usage: "sam [go|join <mã>|start|baosam|pass|leave|stop|info|help]",
    },
    CommandMeta {
        name: "scl",
        aliases: &["music", "nhac"],
        version: "3.0.0",
        role: 0,
        category: "Nhạc",
        description: "Tìm và tải nhạc từ SoundCloud",
        usage: "scl <từ khóa | số thứ tự | next>",
    },
    CommandMeta {
        name: "spam",
        aliases: &["sp", "chui", "tag"],
        version: "4.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Spam tin nhắn có tag người dùng, nhiều ngôn ngữ (admin bot)",
        usage: "spam <@tag|uid> [ngôn ngữ] [tin nhắn] [-t số lần] [-d giây] | spam off | reload | list | lang",
    },
    CommandMeta {
        name: "spamsticker",
        aliases: &["sst", "sticker"],
        version: "3.1.0",
        role: 2,
        category: "Hệ thống",
        description: "Spam sticker hiệu ứng màn hình (admin bot)",
        usage: "spamsticker on [số lần] | spamsticker off | list | test | reload",
    },
    CommandMeta {
        name: "stats",
        aliases: &["thongke", "metrics"],
        version: "3.0.0",
        role: 0,
        category: "Hệ thống",
        description: "Thống kê hoạt động bot và cache dạng Canvas",
        usage: "stats",
    },
    CommandMeta {
        name: "status",
        aliases: &["tinhtrang", "system"],
        version: "2.1.0",
        role: 0,
        category: "MyBot",
        description: "Bảng trạng thái bot và thiết bị theo thiết kế chuẩn",
        usage: "status",
    },
    CommandMeta {
        name: "stk",
        aliases: &[],
        version: "2.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Xem menu Discord và tạo sticker bằng một trong 200 khung",
        usage: "stk dis <số> | stk dis muc <số> (reply ảnh/sticker/GIF/video)",
    },
    CommandMeta {
        name: "style",
        aliases: &[],
        version: "1.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Đổi giao diện menu và thông báo của bot",
        usage: "style [menu <1-7|random|next|reset>|tb <1|2>]",
    },
    CommandMeta {
        name: "theme",
        aliases: &["menutheme", "doimau", "wallpaper"],
        version: "3.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Chọn ảnh nền Aurora cho toàn bộ Canvas của bot",
        usage: "theme [1|2|3|random|next|reset]",
    },
    CommandMeta {
        name: "tiktok",
        aliases: &["tik"],
        version: "2.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Tải video/nhạc TikTok theo link",
        usage: "tiktok <link TikTok/Douyin>",
    },
    CommandMeta {
        name: "tlmn",
        aliases: &["tienlen", "tienlenmiennam"],
        version: "1.0.0",
        role: 0,
        category: "Game",
        description: "Tiến Lên Miền Nam 2–4 người, bàn bài riêng và xu ảo",
        usage: "tlmn [go|join|leave|cuoc|info|bxh|pay|on|off|nap]",
    },
    CommandMeta {
        name: "topchat",
        aliases: &["topmsg"],
        version: "1.4.0",
        role: 0,
        category: "Tiện ích",
        description: "Tìm thành viên gửi nhiều tin nhắn nhất trong ngày của nhóm",
        usage: "topchat",
    },
    CommandMeta {
        name: "tt",
        aliases: &[],
        version: "1.0.0",
        role: 0,
        category: "Game",
        description: "Phi Thăng Tiên Giới — tu tiên theo nhóm",
        usage: "tt [hd|hoso|linhcan|daohieu|diemdanh|on|off|join|out]",
    },
    CommandMeta {
        name: "tuhuy",
        aliases: &["tựhủy"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Gửi tin nhắn tự hủy sau N giây (thẻ Canvas)",
        usage: "tựhủy <giây 5-300> <nội dung>",
    },
    CommandMeta {
        name: "update",
        aliases: &["up", "capnhat"],
        version: "1.0.0",
        role: 2,
        category: "Hệ thống",
        description: "Lấy mã nguồn mới nhất từ GitHub main và tự khởi động lại bot",
        usage: "update",
    },
    CommandMeta {
        name: "vdgirl",
        aliases: &["vdgai"],
        version: "1.0.6",
        role: 0,
        category: "Giải trí",
        description: "Xem video ngẫu nhiên",
        usage: "vdgirl",
    },
    CommandMeta {
        name: "welcome",
        aliases: &["wel"],
        version: "1.1.0",
        role: 2,
        category: "Quản lý nhóm",
        description: "Quản lý lời chào thành viên mới bằng Canvas",
        usage: "welcome | welcome on|off | welcome test",
    },
    CommandMeta {
        name: "ve",
        aliases: &["vẽ"],
        version: "1.0.0",
        role: 0,
        category: "AI",
        description: "Vẽ tranh theo mô tả bằng AI (OpenAI Images)",
        usage: "vẽ <mô tả>",
    },
    CommandMeta {
        name: "xemtrom",
        aliases: &["xemtrộm"],
        version: "1.0.0",
        role: 0,
        category: "Tiện ích",
        description: "Xem trước nội dung link (tiêu đề, mô tả, ảnh) mà không cần mở link",
        usage: "xemtrộm <link>",
    },
];

// ===========================================================================
// /cmd — plugins/commands/cmd.js
// ===========================================================================

/// Tìm lệnh theo tên hoặc alias (không phân biệt hoa/thường) — port của
/// findCommand trong cmd.js (`id===key || name===key ||
/// aliases.includes(key)`; id = tên file, trùng tên lệnh trừ cmd.js có
/// name "command" và alias "cmd" nên tra cả hai là đủ).
pub fn find_command(key: &str) -> Option<&'static CommandMeta> {
    let key = key.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    COMMAND_REGISTRY
        .iter()
        .find(|c| c.name == key || c.aliases.iter().any(|a| *a == key))
}

/// Ai được thấy 1 lệnh — port của canSee trong folderMenu.js.
/// role 0: mọi người; role 1: admin hoặc support; role 2: chỉ admin.
pub fn can_see(role: u8, is_admin: bool, is_support: bool) -> bool {
    match role {
        0 => true,
        1 => is_admin || is_support,
        2 => is_admin,
        _ => false,
    }
}

/// Chuẩn hóa tên thư mục/nhóm — port của normalizeFolder trong
/// folderMenu.js: thường, bỏ dấu, đ → d, chỉ giữ [a-z0-9].
pub fn normalize_folder(value: &str) -> String {
    value
        .chars()
        .flat_map(|c| {
            let base = match c {
                'à' | 'á' | 'â' | 'ã' | 'ả' | 'ạ' => 'a',
                'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => 'a',
                'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
                'è' | 'é' | 'ê' | 'ẻ' | 'ẹ' => 'e',
                'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
                'ì' | 'í' | 'î' | 'ỉ' | 'ị' => 'i',
                'ò' | 'ó' | 'ô' | 'õ' | 'ỏ' | 'ọ' => 'o',
                'ơ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o',
                'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' => 'o',
                'ù' | 'ú' | 'û' | 'ủ' | 'ụ' => 'u',
                'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
                'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
                'đ' => 'd',
                _ => c,
            };
            base.to_lowercase()
        })
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// So sánh tên theo kiểu locale "vi" của JS (`localeCompare(b, "vi")`).
/// Các tên lệnh đều là ASCII nên sắp byte là đủ; tên thư mục tiếng Việt
/// thì so sau khi bỏ dấu (a < e < o...), khớp thứ tự JS cho 9 nhóm đã
/// biết (AI, Game, Giải trí, Hành động, Hệ thống, Khác, Nhạc, Nhóm,
/// Tiện ích).
pub fn compare_vi(a: &str, b: &str) -> std::cmp::Ordering {
    normalize_folder(a).cmp(&normalize_folder(b))
}

/// Một nhóm menu trong /menu — port của MENU_GROUPS trong folderMenu.js.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuGroup {
    pub name: &'static str,
    pub slug: &'static str,
    pub icon: &'static str,
    pub description: &'static str,
}

/// Thứ tự nhóm menu của JS (MENU_GROUPS).
pub static MENU_GROUPS: &[MenuGroup] = &[
    MenuGroup { name: "Info", slug: "info", icon: "💡", description: "Thông tin tài khoản & hướng dẫn" },
    MenuGroup { name: "Utility", slug: "public", icon: "🌐", description: "Tiện ích dùng chung cho mọi người" },
    MenuGroup { name: "Music", slug: "music", icon: "🎵", description: "Tìm kiếm và nghe nhạc" },
    MenuGroup { name: "Game", slug: "game", icon: "🎮", description: "Game và hoạt động giải trí" },
    MenuGroup { name: "Tools", slug: "tools", icon: "🧰", description: "Công cụ tự động và xử lý tác vụ" },
    MenuGroup { name: "Anti", slug: "anti", icon: "🛡️", description: "Bảo vệ nhóm và chống spam" },
    MenuGroup { name: "Group", slug: "manager", icon: "👥", description: "Quản lý thành viên và tin nhắn" },
    MenuGroup { name: "Admin", slug: "admin", icon: "👑", description: "Lệnh dành cho quản trị viên" },
    MenuGroup { name: "Bot", slug: "bot", icon: "🤖", description: "Theo dõi và điều khiển hoạt động bot" },
    MenuGroup { name: "Special", slug: "hidden", icon: "🔒", description: "Các lệnh đặc biệt, không hiển thị công khai" },
    MenuGroup { name: "Test", slug: "test", icon: "🧪", description: "Các lệnh đang thử nghiệm" },
];

/// Lệnh nào thuộc nhóm menu nào — port của MENU_COMMAND_GROUPS trong
/// folderMenu.js (tra cứu tĩnh theo tên lệnh).
pub fn menu_group_by_name(name: &str) -> Option<&'static str> {
    match name {
        "id" | "infofb" => Some("info"),
        "card" | "getavt" | "getlink" | "getvd" | "getvoice" | "tiktok" | "afk" | "mybank"
        | "chumo" | "mo" => Some("public"),
        "scl" | "lyric" => Some("music"),
        "noitu" => Some("game"),
        "autodown" | "autosend" | "stk" => Some("tools"),
        "anti" | "antinude" | "antirecall" | "antilink" | "antispam" | "autokick" => Some("anti"),
        "adduser" | "delmsg" => Some("manager"),
        "adc" | "admin" | "reloadconfig" | "restart" | "spam" | "spamsticker" | "theme" => Some("admin"),
        "bot" | "cmd" | "command" | "events" | "jobs" | "stats" | "status" | "mybot" | "style" | "add" => Some("bot"),
        "girl" | "hon" | "noi" | "vdgirl" | "gif" | "meme" | "pin" | "giảadmin" | "kickảo" | "giagiaitan" => Some("hidden"),
        _ => None,
    }
}

/// Nhóm menu của 1 lệnh — port y hệt menuGroupForCommand trong
/// folderMenu.js (tra tĩnh trước, rồi suy ra từ category, cuối cùng
/// "hidden"). Trả None chỉ khi tên rỗng hoặc là "menu" (JS trả null).
pub fn menu_group_for_command(meta: &CommandMeta) -> Option<&'static str> {
    let name = meta.name;
    if name.is_empty() || name == "menu" {
        return None;
    }
    if let Some(slug) = menu_group_by_name(name) {
        return Some(slug);
    }
    let category = normalize_folder(meta.category);
    match category.as_str() {
        "game" => Some("game"),
        "tienich" => {
            if ["id", "infofb"].contains(&name) {
                Some("info")
            } else if ["card", "getavt", "getlink", "getvd", "getvoice", "tiktok"]
                .contains(&name)
            {
                Some("public")
            } else {
                Some("tools")
            }
        }
        "nhac" | "music" => Some("music"),
        "anti" => Some("anti"),
        "nhom" | "quanlynhom" | "group" | "groupmanagement" => {
            if ["anti", "antinude", "antirecall", "antilink", "antispam", "autokick"]
                .contains(&name)
            {
                Some("anti")
            } else {
                Some("manager")
            }
        }
        "hethong" => {
            if ["bot", "cmd", "command", "events", "jobs", "stats", "status"]
                .contains(&name)
            {
                Some("bot")
            } else {
                Some("admin")
            }
        }
        "test" | "thunghiem" | "kiemthu" | "testing" => Some("test"),
        "giaitri" | "hanhdong" | "ai" | "khac" => Some("hidden"),
        _ => Some("hidden"),
    }
}

/// Một nhóm menu kèm các lệnh thấy được — kết quả collectMenuGroups.
#[derive(Debug, Clone)]
pub struct MenuGroupCommands {
    pub group: MenuGroup,
    pub count: usize,
    pub commands: Vec<&'static CommandMeta>,
}

/// Gom lệnh theo nhóm menu — port của collectMenuGroupsFallback trong
/// folderMenu.js: chỉ lệnh người gọi được thấy (canSee), lệnh sắp theo
/// tên, nhóm theo thứ tự MENU_GROUPS, nhóm rỗng bị loại.
pub fn collect_menu_groups(is_admin: bool, is_support: bool) -> Vec<MenuGroupCommands> {
    let mut out: Vec<MenuGroupCommands> = Vec::new();
    for group in MENU_GROUPS {
        let mut commands: Vec<&'static CommandMeta> = COMMAND_REGISTRY
            .iter()
            .filter(|c| can_see(c.role, is_admin, is_support))
            .filter(|c| menu_group_for_command(c) == Some(group.slug))
            .collect();
        commands.sort_by(|a, b| a.name.cmp(b.name));
        if commands.is_empty() {
            continue;
        }
        out.push(MenuGroupCommands {
            group: *group,
            count: commands.len(),
            commands,
        });
    }
    out
}

/// Text của `/cmd list` — y hệt JS:
/// "JOHNTRAN · COMMAND CENTER\n📂 {name} · {count} lệnh · {prefix}{slug}\n...\n\nTổng: {total} lệnh".
pub fn cmd_list_text(prefix: &str, is_admin: bool, is_support: bool) -> String {
    let groups = collect_menu_groups(is_admin, is_support);
    let total: usize = groups.iter().map(|g| g.count).sum();
    let mut lines = vec!["JOHNTRAN · COMMAND CENTER".to_string()];
    for g in &groups {
        lines.push(format!(
            "📂 {} · {} lệnh · {}{}",
            g.group.name, g.count, prefix, g.group.slug
        ));
    }
    lines.push(String::new());
    lines.push(format!("Tổng: {total} lệnh"));
    lines.join("\n")
}

/// Một thư mục lệnh — kết quả collectFolders trong folderMenu.js.
#[derive(Debug, Clone)]
pub struct FolderCommands {
    pub name: String,
    pub slug: String,
    pub icon: String,
    pub description: String,
    pub commands: Vec<&'static CommandMeta>,
}

/// Tên hiển thị của nhóm category — port của canonicalCategory:
/// "hethong" → "Hệ thống", "tienich" → "Tiện ích", còn lại giữ nguyên
/// (rỗng thì "Khác").
pub fn canonical_category(category: &str) -> String {
    let key = normalize_folder(category);
    if key == "hethong" {
        return "Hệ thống".to_string();
    }
    if key == "tienich" {
        return "Tiện ích".to_string();
    }
    let trimmed = category.trim();
    if trimmed.is_empty() {
        "Khác".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Icon/slug/mô tả của 1 thư mục — port của FOLDER_META trong
/// folderMenu.js. Nhóm lạ thì icon 📁, slug chuẩn hóa, hint mặc định.
pub fn folder_meta(category: &str) -> (String, String, String) {
    match category {
        "Tiện ích" => ("🧰".into(), "tienich".into(), "Công cụ hỗ trợ".into()),
        "Hệ thống" => ("⚙️".into(), "hethong".into(), "Quản trị hệ thống".into()),
        "Nhóm" => ("🛡️".into(), "nhom".into(), "Quản lý nhóm".into()),
        "Nhạc" => ("🎵".into(), "nhac".into(), "Âm nhạc trực tuyến".into()),
        "Giải trí" => ("🎮".into(), "giaitri".into(), "Giải trí và thư giãn".into()),
        "Hành động" => ("✨".into(), "hanhdong".into(), "Tương tác thành viên".into()),
        "Game" => ("🎮".into(), "game".into(), "Mini-games and fun".into()),
        "AI" => ("🤖".into(), "ai".into(), "Trí tuệ nhân tạo".into()),
        "Anti" => ("🚫".into(), "anti".into(), "Bảo vệ nhóm".into()),
        "MyBot" => ("🤖".into(), "mybot".into(), "Quản lý bot".into()),
        "Quản lý nhóm" => ("👥".into(), "quanlynhom".into(), "Quản lý thành viên".into()),
        "Khác" => ("📦".into(), "khac".into(), "Các tiện ích khác".into()),
        other => (
            "📁".into(),
            normalize_folder(other),
            format!("Các lệnh thuộc nhóm {other}"),
        ),
    }
}

/// Gom lệnh theo thư mục category — port của collectAllCommands trong
/// folderMenu.js: chỉ lệnh người gọi được thấy, thư mục sắp theo tên
/// (kiểu vi), lệnh trong thư mục sắp theo tên.
pub fn collect_all_commands(is_admin: bool, is_support: bool) -> Vec<FolderCommands> {
    let mut folders: Vec<FolderCommands> = Vec::new();
    // "menu" không thuộc thư mục nào — loại khỏi folders cho khớp
    // /cmd list (menu_group_for_command trả null cho "menu").
    for meta in COMMAND_REGISTRY
        .iter()
        .filter(|c| c.name != "menu")
        .filter(|c| can_see(c.role, is_admin, is_support))
    {
        let category = canonical_category(meta.category);
        let idx = match folders.iter().position(|f| f.name == category) {
            Some(i) => i,
            None => {
                let (icon, slug, description) = folder_meta(&category);
                folders.push(FolderCommands {
                    name: category,
                    slug,
                    icon,
                    description,
                    commands: Vec::new(),
                });
                folders.len() - 1
            }
        };
        folders[idx].commands.push(meta);
    }
    folders.sort_by(|a, b| compare_vi(&a.name, &b.name));
    for f in &mut folders {
        f.commands.sort_by(|a, b| a.name.cmp(b.name));
    }
    folders
}

/// Text của `/cmd folders` — port y hệt renderAllCommands trong
/// folderMenu.js (khung box, `│ ` đầu mỗi dòng).
pub fn cmd_folders_text(
    prefix: &str,
    bot_name: &str,
    version: &str,
    is_admin: bool,
    is_support: bool,
) -> String {
    let groups = collect_all_commands(is_admin, is_support);
    let total: usize = groups.iter().map(|g| g.commands.len()).sum();
    let mut lines: Vec<String> = vec![
        format!("╭━━━〔 {bot_name} · TOÀN BỘ LỆNH 〕━━━╮"),
        format!("│ {} thư mục · {} lệnh", groups.len(), total),
        "├────────────────────────".to_string(),
    ];
    for group in &groups {
        lines.push(format!(
            "│ 〔{} {} · {}〕",
            group.icon,
            group.name,
            group.commands.len()
        ));
        for cmd in &group.commands {
            let usage = if cmd.usage.is_empty() { cmd.name } else { cmd.usage };
            lines.push(format!(
                "│   • {prefix}{usage} — {}",
                cmd.description
            ));
        }
    }
    lines.push("├────────────────────────".to_string());
    lines.push(format!("│ Gõ {prefix}menu để xem thư mục"));
    lines.push("╰────────────────────────".to_string());
    lines.push(format!("{bot_name} · v{version}"));
    lines.join("\n")
}

/// Text của `/cmd info <tên>` — y hệt JS. Không tìm thấy lệnh thì trả
/// "Không tìm thấy lệnh: {name}"; thiếu tên thì trả câu dùng.
pub fn cmd_info_text(name: &str, prefix: &str) -> String {
    if name.trim().is_empty() {
        return "Dùng: /cmd info <tên lệnh>".to_string();
    }
    let Some(meta) = find_command(name) else {
        return format!("Không tìm thấy lệnh: {}", name.trim().to_lowercase());
    };
    let group = menu_group_for_command(meta).unwrap_or("null");
    let usage = if meta.usage.is_empty() {
        meta.name
    } else {
        meta.usage
    };
    format!(
        "THÔNG TIN LỆNH\nTên: {}\nNhóm menu: {}\nMô tả: {}\nQuyền: {}\nCú pháp: {prefix}{usage}\nPhiên bản: {}",
        meta.name, group, meta.description, meta.role, meta.version
    )
}

pub const CMD_NAME: &str = "command";
pub const CMD_ALIASES: &[&str] = &["cmd"];
pub const CMD_ROLE: u8 = 2;

/// Text hướng dẫn khi gọi /cmd không có action hợp lệ — y hệt JS.
pub fn cmd_help_text() -> String {
    "JOHNTRAN · COMMAND CENTER\n/cmd list — Danh sách thư mục menu mới\n/cmd folders — Toàn bộ lệnh\n/cmd info <lệnh> — Chi tiết lệnh\n/cmd load|reload|unload — Bản Rust không nạp/gỡ lệnh lúc chạy, dùng /update"
        .to_string()
}

/// Bản Rust biên dịch sẵn nên KHÔNG nạp/gỡ lệnh lúc chạy như JS.
/// load/reload/unload trả lời rõ ràng như vậy thay vì giả vờ thành
/// công. Các bước kiểm tra (tên hợp lệ, lệnh có tồn tại) giữ đúng
/// thứ tự và câu chữ của JS.
pub fn cmd_not_supported_text() -> String {
    "Bản Rust biên dịch sẵn nên không hỗ trợ nạp/gỡ lệnh lúc chạy. Dùng /update (hoặc /up, /capnhat) để bot tự pull code mới, build lại và restart."
        .to_string()
}

/// Điểm vào duy nhất của /cmd (tên gốc "command", alias "cmd").
/// Router đã kiểm tra admin (role 2) trước khi gọi, như JS
/// handleCommand làm. `bot_name`/`version` lấy từ package (menu.js
/// dùng package.json version; router truyền vào).
pub fn cmd_step(
    args: &[String],
    prefix: &str,
    bot_name: &str,
    version: &str,
    is_admin: bool,
    is_support: bool,
) -> AdminStep {
    let action = args
        .first()
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_else(|| "help".to_string());
    let name = args
        .get(1)
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    match action.as_str() {
        "list" => AdminStep::Reply(cmd_list_text(prefix, is_admin, is_support)),
        "folders" => AdminStep::Reply(cmd_folders_text(
            prefix, bot_name, version, is_admin, is_support,
        )),
        "info" => AdminStep::Reply(cmd_info_text(&name, prefix)),
        "load" | "reload" => {
            // Bản Rust biên dịch sẵn: không có "nạp file lệnh" lúc chạy
            // như JS (không còn plugins/commands/*.js). Mọi tên — kể cả
            // "all" (nạp hết) hay tên lạ — đều trỏ sang /update.
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return AdminStep::Reply("Dùng: /cmd load <tên file lệnh>".to_string());
            }
            if name == "all" {
                return AdminStep::Reply(
                    "Nạp lại toàn bộ lệnh (load all) ở bản Rust chính là cập nhật bot: dùng /update (hoặc /up, /capnhat) để bot tự pull code mới, build lại và restart."
                        .to_string(),
                );
            }
            AdminStep::Reply(cmd_not_supported_text())
        }
        "unload" => {
            // Bản Rust biên dịch sẵn: không có trạng thái "đã tải/chưa
            // tải" như JS — gỡ lệnh cũng trỏ sang /update.
            if name.is_empty() {
                return AdminStep::Reply("Dùng: /cmd unload <tên lệnh>".to_string());
            }
            AdminStep::Reply(cmd_not_supported_text())
        }
        _ => AdminStep::Reply(cmd_help_text()),
    }
}

// ===========================================================================
// /events — plugins/commands/events.js
// ===========================================================================

pub const EVENTS_NAME: &str = "events";
pub const EVENTS_ALIASES: &[&str] = &["event", "sk"];
pub const EVENTS_ROLE: u8 = 2;

/// 1 sự kiện tự động — EVENTS trong events.js.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventField {
    Welcome,
    Bye,
    Rank,
    Guard,
}

impl EventField {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::Bye => "bye",
            Self::Rank => "rank",
            Self::Guard => "guard",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Welcome => "Chào thành viên mới",
            Self::Bye => "Tạm biệt thành viên rời nhóm",
            Self::Rank => "Level / EXP theo tin nhắn",
            Self::Guard => "Cảnh cáo link lạ và từ cấm",
        }
    }
    /// Tên cờ trong ThreadData.
    pub fn field(&self) -> &'static str {
        match self {
            Self::Welcome => "event_welcome",
            Self::Bye => "event_bye",
            Self::Rank => "event_rank",
            Self::Guard => "event_guard",
        }
    }
    pub fn from_key(key: &str) -> Option<EventField> {
        let lower = key.trim().to_lowercase();
        match lower.as_str() {
            "welcome" => Some(EventField::Welcome),
            "bye" => Some(EventField::Bye),
            "rank" => Some(EventField::Rank),
            "guard" => Some(EventField::Guard),
            _ => None,
        }
    }
}

pub static EVENT_FIELDS: &[EventField] = &[
    EventField::Welcome,
    EventField::Bye,
    EventField::Rank,
    EventField::Guard,
];

/// Cờ hiện tại của 1 sự kiện trong ThreadData (chưa có cờ → TẮT).
/// Welcome đọc `event_welcome` rồi fallback `welcome` (dữ liệu cũ chỉ
/// có `welcome` — như `welcome_display_state` của syscmds): hai lệnh
/// `/welcome` và `/events` không được lệch nhau chỉ vì record cũ.
pub fn event_flag(data: &ThreadData, field: EventField) -> bool {
    match field {
        EventField::Welcome => data.event_welcome.or(data.welcome).unwrap_or(false),
        EventField::Bye => data.event_bye.unwrap_or(false),
        EventField::Rank => data.event_rank.unwrap_or(false),
        EventField::Guard => data.event_guard.unwrap_or(false),
    }
}

/// Danh sách host guard được phép của nhóm (chưa có → rỗng).
pub fn event_hosts(data: &ThreadData) -> Vec<String> {
    data.guard_allowed_hosts.clone().unwrap_or_default()
}

/// Text trạng thái — port y hệt statusText trong events.js.
pub fn events_status_text(data: &ThreadData, prefix: &str) -> String {
    let mut lines = vec![
        format!("Bật tắt: {prefix}events <tên> on|off"),
        "Tên: welcome | bye | rank | guard".to_string(),
        String::new(),
    ];
    for f in EVENT_FIELDS {
        let state = if event_flag(data, *f) {
            "BẬT ✅"
        } else {
            "TẮT ❌"
        };
        lines.push(format!("• {}: {}", f.label(), state));
    }
    lines.join("\n")
}

/// Spec JSON cho thẻ Canvas "events" (mode "status") — đúng trường JS
/// gọi renderCanvas("events", {mode, prefix, events}).
pub fn events_status_spec(data: &ThreadData, prefix: &str) -> Value {
    json!({
        "type": "events",
        "theme": "Aurora Cyber",
        "mode": "status",
        "prefix": prefix,
        "events": EVENT_FIELDS.iter().map(|f| json!({
            "key": f.key(),
            "label": f.label(),
            "enabled": event_flag(data, *f),
        })).collect::<Vec<_>>(),
    })
}

/// Text danh sách host — port của fallback trong sendHostsCard.
pub fn events_hosts_text(hosts: &[String], prefix: &str) -> String {
    let list = if hosts.is_empty() {
        "Chưa thêm host nào. Bot đang dùng danh sách mặc định.".to_string()
    } else {
        hosts
            .iter()
            .map(|h| format!("• {h}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("Danh sách host được phép:\n{list}\n\nThêm host: {prefix}events guard allow <host>")
}

/// Spec JSON cho thẻ Canvas "events" (mode "hosts").
pub fn events_hosts_spec(hosts: &[String], prefix: &str) -> Value {
    json!({
        "type": "events",
        "theme": "Aurora Cyber",
        "mode": "hosts",
        "hosts": hosts,
        "prefix": prefix,
    })
}

/// Chuẩn hóa host — port của JS: thường, bỏ scheme, bỏ mọi thứ sau `/`.
pub fn normalize_guard_host(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let no_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    match no_scheme.find('/') {
        Some(i) => no_scheme[..i].to_string(),
        None => no_scheme.to_string(),
    }
}

/// Dòng thông báo của thẻ Anti-Guard — "✓ Đã bật/tắt thành công chế độ
/// Anti-Guard cho nhóm!" (như ToggleNotice.text của anti).
pub fn guard_notice_text(enabled: bool) -> String {
    format!(
        "✓ Đã {} thành công chế độ Anti-Guard cho nhóm!",
        if enabled { "bật" } else { "tắt" }
    )
}

/// Spec JSON cho thẻ thông báo "Anti-Guard" — đúng shape thẻ notice của
/// sendAntiToggleNotice (core/runtime/antiToggle.js): vẽ Canvas "card",
/// lỗi thì gửi [`guard_notice_fallback_text`].
pub fn guard_notice_spec(enabled: bool) -> Value {
    let detail = "Quét link lạ, link mời nhóm Zalo và từ cấm; 3 lần cảnh cáo, vi phạm lần thứ 4 mới kick.";
    json!({
        "type": "card",
        "brand": "JOHNTRAN",
        "chip": if enabled { "ANTI / ENABLED" } else { "ANTI / DISABLED" },
        "theme": "success",
        "title": "THÔNG BÁO HỆ THỐNG",
        "subtitle": guard_notice_text(enabled),
        "sections": [{
            "title": "CẬP NHẬT BẢO VỆ NHÓM",
            "lines": ["Anti-Guard", if enabled { "Trạng thái: ĐANG BẬT" } else { "Trạng thái: ĐANG TẮT" }, detail]
        }],
        "footer": "JOHNTRAN  •  GROUP SECURITY"
    })
}

/// Text dự phòng khi vẽ thẻ Anti-Guard lỗi — y hệt fallback() của JS:
/// "ℹ️ THÔNG BÁO HỆ THỐNG\n✓ Đã ...".
pub fn guard_notice_fallback_text(enabled: bool) -> String {
    format!("ℹ️ THÔNG BÁO HỆ THỐNG\n{}", guard_notice_text(enabled))
}

/// Điểm vào duy nhất của /events. `data` là ThreadData hiện tại của nhóm
/// (router đã đọc trước), `prefix` từ config.
/// - Không phải nhóm → "Lệnh chỉ dùng trong nhóm."
/// - Không args hoặc tên sự kiện lạ → thẻ trạng thái.
/// - guard allow [host] → thêm host hoặc thẻ danh sách host.
/// - on/off → ghi cờ (guard thì gửi thẻ Anti-Guard, còn lại text).
pub fn events_step(
    is_group: bool,
    thread_id: &str,
    data: &ThreadData,
    args: &[String],
    prefix: &str,
) -> AdminStep {
    if !is_group {
        return AdminStep::Reply("Lệnh chỉ dùng trong nhóm.".to_string());
    }
    let key = args
        .first()
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    let Some(field) = EventField::from_key(&key) else {
        // Không args hoặc tên lạ → thẻ trạng thái (như JS: !args[0] || !target).
        return AdminStep::RenderEventsStatusCard {
            spec: events_status_spec(data, prefix),
        };
    };
    let action = args
        .get(1)
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    if field == EventField::Guard
        && ["allow", "allowed", "host", "hosts"].contains(&action.as_str())
    {
        if action == "allow" {
            if let Some(raw_host) = args.get(2) {
                let host = normalize_guard_host(raw_host);
                let mut hosts = event_hosts(data);
                if !hosts.contains(&host) {
                    hosts.push(host.clone());
                }
                return AdminStep::SetEventHostsThenReply {
                    thread_id: thread_id.to_string(),
                    hosts,
                    text: format!("Đã cho phép host: {host}"),
                };
            }
        }
        return AdminStep::RenderEventsHostsCard {
            spec: events_hosts_spec(&event_hosts(data), prefix),
        };
    }
    if action != "on" && action != "off" {
        return AdminStep::Reply(format!(
            "Thiếu trạng thái. Dùng: {prefix}events {} on|off",
            field.key()
        ));
    }
    let enabled = action == "on";
    if field == EventField::Guard {
        return AdminStep::SetEventFlagThenGuardNotice {
            thread_id: thread_id.to_string(),
            enabled,
        };
    }
    AdminStep::SetEventFlagThenReply {
        thread_id: thread_id.to_string(),
        field,
        enabled,
        text: format!(
            "{} đã {}.",
            field.label(),
            if enabled { "BẬT" } else { "TẮT" }
        ),
    }
}

// ===========================================================================
// /admin — plugins/commands/admin.js
// ===========================================================================

pub const ADMIN_CMD_NAME: &str = "admin";
pub const ADMIN_CMD_ROLE: u8 = 2;

/// Danh sách admin hay support — admin.js dùng global.users.admin /
/// support (config admin_bot / support_bot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminList {
    Admin,
    Support,
}

impl AdminList {
    /// Key mảng trong file config.
    pub fn key(&self) -> &'static str {
        match self {
            AdminList::Admin => "admin_bot",
            AdminList::Support => "support_bot",
        }
    }
    /// Nhãn hiển thị trong câu trả lời ("admin bot" / "support bot").
    pub fn label(&self) -> &'static str {
        match self {
            AdminList::Admin => "admin bot",
            AdminList::Support => "support bot",
        }
    }
}

/// Thêm hay gỡ khỏi danh sách.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminListAction {
    Added,
    Removed,
}

/// 1 người trong danh sách — tên hiển thị lấy qua getUserInfo
/// ("(Không rõ)" khi không lấy được, như mapEntries của JS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminEntry {
    pub name: String,
    pub uid: String,
}

/// Tách target IDs từ args — port của admin.js: mentions trước (router
/// truyền vào), không có mentions thì args[1..] nối lại, tách theo
/// khoảng trắng/dấu phẩy, chỉ giữ chuỗi toàn chữ số, khác rỗng.
/// (JS dùng !isNaN nên "12.5" cũng qua — UID thực tế không bao giờ là
/// số thập phân nên bản Rust chỉ nhận chữ số, chặt hơn một chút.)
pub fn parse_admin_targets(mention_uids: &[String], args: &[String]) -> Vec<String> {
    if !mention_uids.is_empty() {
        return mention_uids.to_vec();
    }
    if args.len() <= 1 {
        return Vec::new();
    }
    args[1..]
        .join(" ")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .map(|s| s.to_string())
        .collect()
}

/// Thay mảng TOML `key = [...]` (một dòng hoặc trải nhiều dòng) bằng
/// mảng mới một dòng. Trả None nếu trong text không có dòng `key = [`
/// (khi đó caller dùng nhánh YAML). UID chỉ gồm chữ số nên việc tìm
/// `]` kết thúc mảng theo dòng là đủ.
fn replace_toml_array(text: &str, key: &str, new_array: &[String]) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    let mut lines = text.lines().peekable();
    let mut replaced = false;
    while let Some(line) = lines.next() {
        if !replaced {
            let trimmed = line.trim_start();
            // Khớp đúng "key =" (không khớp "key_extra =" nhờ dấu "=").
            let after_eq = trimmed
                .strip_prefix(&format!("{key} ="))
                .or_else(|| trimmed.strip_prefix(&format!("{key}=")))
                .map(|s| s.trim());
            if let Some(rest) = after_eq {
                if rest.starts_with('[') {
                    let indent: String =
                        line.chars().take_while(|c| c.is_whitespace()).collect();
                    let items: Vec<String> =
                        new_array.iter().map(|s| format!("\"{s}\"")).collect();
                    out.push(format!("{indent}{key} = [{}]", items.join(", ")));
                    // Bỏ các dòng còn lại của mảng cũ (tới dòng chứa ']').
                    if !rest.contains(']') {
                        while let Some(next) = lines.next() {
                            if next.contains(']') {
                                break;
                            }
                        }
                    }
                    replaced = true;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !replaced {
        return None;
    }
    let mut result = out.join("\n");
    if text.ends_with('\n') {
        result.push('\n');
    }
    Some(result)
}

/// Viết lại mảng trong file config — port y hệt updateConfigArray trong
/// utils/config.js, mở rộng cho cả hai định dạng:
/// - TOML: tìm dòng `key = [...]` (mảng có thể trải nhiều dòng), thay
///   bằng mảng mới một dòng `key = ["a", "b"]`.
/// - YAML: tìm dòng `key:` đầu tiên, thay các dòng `- "..."` ngay sau
///   nó bằng mảng mới (giữ nguyên indent, giữ nguyên phần còn lại
///   của file). Router ghi kết quả xuống file config rồi reload config.
pub fn update_config_array_text(text: &str, key: &str, new_array: &[String]) -> String {
    if let Some(out) = replace_toml_array(text, key, new_array) {
        return out;
    }
    let yaml = text;
    let mut out: Vec<String> = Vec::new();
    let mut lines = yaml.lines().peekable();
    let mut replaced = false;
    while let Some(line) = lines.next() {
        if !replaced {
            let trimmed = line.trim_start();
            // Khớp đúng "key:" (không khớp "admin_bot_x:" nhờ dấu ":").
            if trimmed.starts_with(&format!("{key}:")) {
                let indent: String =
                    line.chars().take_while(|c| c.is_whitespace()).collect();
                out.push(format!("{indent}{key}:"));
                for item in new_array {
                    out.push(format!("{indent}  - \"{item}\""));
                }
                // Bỏ các dòng "- ..." cũ ngay sau dòng key.
                while let Some(next) = lines.peek() {
                    if next.trim_start().starts_with('-') {
                        lines.next();
                    } else {
                        break;
                    }
                }
                replaced = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    // Giữ nguyên ký tự xuống dòng cuối như file gốc.
    let mut result = out.join("\n");
    if yaml.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Render text thuần từ fallback spec của thẻ Canvas (JS reply.card):
/// title, subtitle, các section (title + lines/items), footer.
pub fn card_fallback_text(spec: &Value) -> String {
    let fb = spec.get("fallback").unwrap_or(spec);
    let mut lines: Vec<String> = Vec::new();
    if let Some(t) = fb.get("title").and_then(|v| v.as_str()) {
        if !t.is_empty() {
            lines.push(t.to_string());
        }
    }
    if let Some(s) = fb.get("subtitle").and_then(|v| v.as_str()) {
        if !s.is_empty() {
            lines.push(s.to_string());
        }
    }
    if let Some(sections) = fb.get("sections").and_then(|v| v.as_array()) {
        for section in sections {
            if let Some(t) = section.get("title").and_then(|v| v.as_str()) {
                lines.push(t.to_string());
            }
            if let Some(ls) = section.get("lines").and_then(|v| v.as_array()) {
                for l in ls {
                    if let Some(s) = l.as_str() {
                        lines.push(s.to_string());
                    }
                }
            }
            if let Some(items) = section.get("items").and_then(|v| v.as_array()) {
                for item in items {
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let uid = item.get("uid").and_then(|v| v.as_str()).unwrap_or("");
                    if uid.is_empty() {
                        lines.push(name.to_string());
                    } else {
                        lines.push(format!("{name} — {uid}"));
                    }
                }
            }
        }
    }
    if let Some(f) = fb.get("footer").and_then(|v| v.as_str()) {
        if !f.is_empty() {
            lines.push(f.to_string());
        }
    }
    lines.join("\n")
}

/// Tính mảng mới cho add/rm/sp/rmsp — port của processAdd/processRemove
/// trong admin.js (chỉ tính toán, không ghi file: router ghi config
/// rồi vẽ thẻ).
fn admin_list_change(
    list: AdminList,
    action: AdminListAction,
    current: &[String],
    targets: &[String],
) -> AdminStep {
    let label = list.label();
    if targets.is_empty() {
        return AdminStep::Reply(match action {
            AdminListAction::Added => {
                format!("Vui lòng nhập ID hoặc tag người dùng cần thêm làm {label}.")
            }
            AdminListAction::Removed => {
                format!("Vui lòng nhập ID hoặc tag người dùng cần gỡ khỏi {label}.")
            }
        });
    }
    match action {
        AdminListAction::Added => {
            let new_ids: Vec<String> = targets
                .iter()
                .filter(|id| !current.contains(id))
                .cloned()
                .collect();
            if new_ids.is_empty() {
                return AdminStep::Reply(
                    "Không có người dùng nào mới cần thêm.".to_string(),
                );
            }
            let mut updated = current.to_vec();
            updated.extend(new_ids.iter().cloned());
            AdminStep::UpdateAdminList {
                list,
                key: list.key(),
                updated,
                changed: new_ids,
                action,
            }
        }
        AdminListAction::Removed => {
            let existing: Vec<String> = targets
                .iter()
                .filter(|id| current.contains(id))
                .cloned()
                .collect();
            if existing.is_empty() {
                return AdminStep::Reply(
                    "Không có người dùng nào trong danh sách hiện tại.".to_string(),
                );
            }
            let updated: Vec<String> = current
                .iter()
                .filter(|id| !existing.contains(id))
                .cloned()
                .collect();
            AdminStep::UpdateAdminList {
                list,
                key: list.key(),
                updated,
                changed: existing,
                action,
            }
        }
    }
}

/// Spec JSON cho thẻ "admin" sau add/rm/sp/rmsp — đúng trường JS gọi
/// renderCanvas("admin", {...}), cộng "type": "admin" để canvas
/// dispatch (renderer "admin" chưa có — worker Canvas sẽ thêm).
pub fn admin_update_spec(
    list: AdminList,
    action: AdminListAction,
    entries: &[AdminEntry],
    bot_name: &str,
) -> Value {
    let (title, section_title, theme) = match (list, action) {
        (AdminList::Admin, AdminListAction::Added) => {
            ("Đã thêm admin bot", "DANH SÁCH ĐÃ THÊM", "success")
        }
        (AdminList::Admin, AdminListAction::Removed) => {
            ("Đã gỡ admin bot", "DANH SÁCH ĐÃ GỠ", "warn")
        }
        (AdminList::Support, AdminListAction::Added) => {
            ("Đã thêm support bot", "DANH SÁCH ĐÃ THÊM", "success")
        }
        (AdminList::Support, AdminListAction::Removed) => {
            ("Đã gỡ support bot", "DANH SÁCH ĐÃ GỠ", "warn")
        }
    };
    let subtitle = format!("Số lượng: {}", entries.len());
    let lines: Vec<String> = entries
        .iter()
        .map(|e| format!("{} — {}", e.name, e.uid))
        .collect();
    json!({
        "type": "admin",
        "title": title,
        "subtitle": subtitle,
        "meta": "ACCESS UPDATED",
        "sections": [{ "title": section_title, "items": entries.iter().map(|e| json!({"name": e.name, "uid": e.uid})).collect::<Vec<_>>() }],
        "footer": bot_name,
        "fallback": {
            "theme": theme,
            "title": title,
            "subtitle": subtitle,
            "sections": [{ "title": "Danh sách", "lines": lines }],
            "footer": bot_name
        }
    })
}

/// Text dự phòng khi vẽ thẻ admin lỗi.
pub fn admin_update_fallback_text(
    list: AdminList,
    action: AdminListAction,
    entries: &[AdminEntry],
    bot_name: &str,
) -> String {
    card_fallback_text(&admin_update_spec(list, action, entries, bot_name))
}

/// Spec JSON cho thẻ "DANH SÁCH QUẢN TRỊ" — đúng trường JS.
pub fn admin_list_spec(
    admins: &[AdminEntry],
    supports: &[AdminEntry],
    bot_name: &str,
) -> Value {
    let admin_items: Vec<Value> = if admins.is_empty() {
        vec![json!({"name": "Không có admin nào", "uid": ""})]
    } else {
        admins
            .iter()
            .map(|e| json!({"name": e.name, "uid": e.uid}))
            .collect()
    };
    let support_items: Vec<Value> = if supports.is_empty() {
        vec![json!({"name": "Không có support nào", "uid": ""})]
    } else {
        supports
            .iter()
            .map(|e| json!({"name": e.name, "uid": e.uid}))
            .collect()
    };
    let admin_lines: Vec<String> = if admins.is_empty() {
        vec!["Không có admin nào.".to_string()]
    } else {
        admins
            .iter()
            .map(|e| format!("{} — {}", e.name, e.uid))
            .collect()
    };
    let support_lines: Vec<String> = if supports.is_empty() {
        vec!["Không có support nào.".to_string()]
    } else {
        supports
            .iter()
            .map(|e| format!("{} — {}", e.name, e.uid))
            .collect()
    };
    json!({
        "type": "admin",
        "title": "DANH SÁCH QUẢN TRỊ",
        "subtitle": format!("Admin: {}  ·  Support: {}", admins.len(), supports.len()),
        "meta": "ADMIN DIRECTORY",
        "sections": [
            { "title": "ADMIN BOT", "items": admin_items },
            { "title": "SUPPORT BOT", "items": support_items }
        ],
        "footer": bot_name,
        "fallback": {
            "theme": "brand",
            "title": "Danh sách quản trị",
            "subtitle": format!("Admin: {} • Support: {}", admins.len(), supports.len()),
            "sections": [
                { "title": "Admin Bot", "lines": admin_lines },
                { "title": "Support Bot", "lines": support_lines }
            ],
            "footer": bot_name
        }
    })
}

/// Text dự phòng khi vẽ thẻ danh sách quản trị lỗi.
pub fn admin_list_fallback_text(
    admins: &[AdminEntry],
    supports: &[AdminEntry],
    bot_name: &str,
) -> String {
    card_fallback_text(&admin_list_spec(admins, supports, bot_name))
}

/// 8 dòng hướng dẫn trong thẻ /admin — y hệt JS.
pub fn admin_help_commands() -> Vec<(&'static str, &'static str)> {
    vec![
        ("admin add [@tag/ID...]", "Thêm admin"),
        ("admin rm [@tag/ID...]", "Gỡ admin"),
        ("admin sp [@tag/ID...]", "Thêm support"),
        ("admin rmsp [@tag/ID...]", "Gỡ support"),
        ("admin list", "Xem danh sách"),
        ("admin adminonly", "Bật/tắt chỉ admin dùng bot"),
        ("admin supportonly", "Bật/tắt chỉ support dùng bot"),
        ("admin boxonly", "Bật/tắt chỉ cho phép trong nhóm"),
    ]
}

/// Spec JSON cho thẻ hướng dẫn /admin (không có action hợp lệ).
pub fn admin_help_spec(bot_name: &str) -> Value {
    let commands = admin_help_commands();
    json!({
        "type": "admin",
        "title": "QUẢN LÝ ADMIN BOT",
        "subtitle": "Lệnh quản trị và phân quyền",
        "meta": "ADMIN GUIDE",
        "sections": [{ "title": "CÁC LỆNH", "items": commands.iter().map(|(c, d)| json!({"name": c, "uid": d})).collect::<Vec<_>>() }],
        "footer": bot_name,
        "fallback": {
            "theme": "brand",
            "title": "Quản lý admin bot",
            "sections": [{ "title": "Lệnh", "lines": commands.iter().map(|(c, d)| format!("{c} — {d}")).collect::<Vec<_>>() }],
            "footer": bot_name
        }
    })
}

/// Text dự phòng khi vẽ thẻ hướng dẫn /admin lỗi.
pub fn admin_help_fallback_text(bot_name: &str) -> String {
    card_fallback_text(&admin_help_spec(bot_name))
}

/// Điểm vào duy nhất của /admin. Router đã kiểm tra admin (role 2).
/// - `mention_uids`: uid từ mentions của tin nhắn (ưu tiên như JS).
/// - `args`: toàn bộ args sau tên lệnh.
/// - `admins`/`supports`: danh sách hiện tại (config admin_bot /
///   support_bot).
/// - `thread_id`/`data`: nhóm hiện tại + ThreadData (cho
///   adminonly/supportonly/boxonly).
/// - `bot_name`: tên bot cho footer thẻ.
pub fn admin_cmd_step(
    args: &[String],
    mention_uids: &[String],
    admins: &[String],
    supports: &[String],
    thread_id: &str,
    data: &ThreadData,
    bot_name: &str,
) -> AdminStep {
    let action = args
        .first()
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    let targets = parse_admin_targets(mention_uids, args);
    match action.as_str() {
        "add" => admin_list_change(AdminList::Admin, AdminListAction::Added, admins, &targets),
        "rm" => admin_list_change(AdminList::Admin, AdminListAction::Removed, admins, &targets),
        "sp" => admin_list_change(
            AdminList::Support,
            AdminListAction::Added,
            supports,
            &targets,
        ),
        "rmsp" => admin_list_change(
            AdminList::Support,
            AdminListAction::Removed,
            supports,
            &targets,
        ),
        "list" => AdminStep::RenderAdminListCard {
            admins: admins.to_vec(),
            supports: supports.to_vec(),
        },
        "adminonly" | "supportonly" | "boxonly" => {
            let key = match action.as_str() {
                "adminonly" => "admin_only",
                "supportonly" => "support_only",
                _ => "box_only",
            };
            let current = match key {
                "admin_only" => data.admin_only.unwrap_or(false),
                "support_only" => data.support_only.unwrap_or(false),
                _ => data.box_only.unwrap_or(false),
            };
            let new_value = !current;
            AdminStep::SetThreadBoolThenReply {
                thread_id: thread_id.to_string(),
                key,
                enabled: new_value,
                text: format!(
                    "Đã {} chế độ {}.",
                    if new_value { "bật" } else { "tắt" },
                    key.replacen('_', " ", 1)
                ),
            }
        }
        _ => AdminStep::RenderAdminHelpCard {
            bot_name: bot_name.to_string(),
        },
    }
}

#[cfg(test)]
mod cmd_events_admin_tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn thread_data() -> ThreadData {
        ThreadData::default()
    }

    // --- registry ---

    #[test]
    fn registry_du_83_lenh_va_tim_dung() {
        assert_eq!(COMMAND_REGISTRY.len(), 83);
        let names: Vec<&str> = COMMAND_REGISTRY.iter().map(|c| c.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(names.len(), sorted.len(), "trùng tên lệnh");
        // Tra theo tên, alias, không phân biệt hoa thường.
        assert_eq!(find_command("cmd").unwrap().name, "command");
        assert_eq!(find_command("command").unwrap().name, "command");
        assert_eq!(find_command("tinhtrang").unwrap().name, "status");
        assert_eq!(find_command("RS").unwrap().name, "restart");
        // /đoạtxá: tên ASCII + alias có dấu, role 0, nhóm Special.
        assert_eq!(find_command("doatxa").unwrap().name, "doatxa");
        assert_eq!(find_command("đoạtxá").unwrap().name, "doatxa");
        assert_eq!(find_command("doatxa").unwrap().role, 0);
        assert_eq!(find_command("doatxa").unwrap().category, "Hành động");
        assert_eq!(
            menu_group_for_command(find_command("doatxa").unwrap()),
            Some("hidden")
        );
        assert_eq!(find_command("hôn").unwrap().name, "hon");
        assert!(find_command("khong-co-lenh-nay").is_none());
        assert!(find_command("").is_none());
        // /giảgiảitán: tên gốc không dấu "giagiaitan", alias giữ dấu,
        // role 0 (mọi người dùng được), nhóm menu "hidden".
        assert_eq!(find_command("giagiaitan").unwrap().name, "giagiaitan");
        assert_eq!(find_command("giảgiảitán").unwrap().name, "giagiaitan");
        assert_eq!(find_command("GIẢGIẢITÁN").unwrap().name, "giagiaitan");
        assert_eq!(find_command("giagiaitan").unwrap().role, 0);
        assert_eq!(find_command("giagiaitan").unwrap().category, "Giải trí");
        assert_eq!(
            menu_group_for_command(find_command("giagiaitan").unwrap()),
            Some("hidden")
        );
        // scl/stk là 2 lệnh đặc biệt không có config chuẩn.
        assert_eq!(find_command("scl").unwrap().category, "Nhạc");
        assert_eq!(find_command("stk").unwrap().version, "2.0.0");
        // /ask: tìm được, role 0, nhóm menu "hidden" (category AI như /noi).
        assert_eq!(find_command("ask").unwrap().role, 0);
        assert_eq!(find_command("ask").unwrap().category, "AI");
        // /style: tìm được, role 2 (chỉ QTV Bot/Admin), nhóm menu "bot".
        assert_eq!(find_command("style").unwrap().role, 2);
        assert_eq!(find_command("style").unwrap().category, "Hệ thống");
        // /giảadmin: tìm được cả tên có dấu lẫn alias không dấu, role 0,
        // category "Hành động", nhóm menu "hidden" (như /hon).
        assert_eq!(find_command("giảadmin").unwrap().name, "giảadmin");
        assert_eq!(find_command("giaadmin").unwrap().name, "giảadmin");
        assert_eq!(find_command("giảadmin").unwrap().role, 0);
        assert_eq!(find_command("giảadmin").unwrap().category, "Hành động");
        assert_eq!(
            menu_group_for_command(find_command("giảadmin").unwrap()),
            Some("hidden")
        );
        // /mybank: tìm được, role 0, category "Tiện ích", nhóm menu "public".
        assert_eq!(find_command("mybank").unwrap().role, 0);
        assert_eq!(find_command("mybank").unwrap().category, "Tiện ích");
        assert_eq!(find_command("mybank").unwrap().usage, "mybank");
        // /ve: tên chính "ve" (ASCII, quy ước repo), alias "vẽ" (hiển
        // thị menu vẫn "vẽ"); tìm được cả 2 dạng, role 0, nhóm menu
        // "hidden" (category AI như /ask).
        assert_eq!(find_command("ve").unwrap().name, "ve");
        assert_eq!(find_command("vẽ").unwrap().name, "ve");
        assert_eq!(find_command("VẼ").unwrap().name, "ve");
        assert_eq!(find_command("ve").unwrap().role, 0);
        assert_eq!(find_command("ve").unwrap().category, "AI");
        assert_eq!(find_command("ve").unwrap().usage, "vẽ <mô tả>");
        // /tt: lệnh game mới (GĐ1 Tu Tiên), alias "tt" của tiktok đã gỡ
        // để /tt không còn trỏ sang tiktok.
        assert_eq!(find_command("tt").unwrap().name, "tt");
        assert_eq!(find_command("tt").unwrap().role, 0);
        assert_eq!(find_command("tt").unwrap().category, "Game");
        assert_eq!(find_command("tik").unwrap().name, "tiktok");
        assert_eq!(find_command("add").unwrap().role, 2);
        assert_eq!(find_command("add").unwrap().category, "Hệ thống");
        assert_eq!(find_command("add").unwrap().usage, "add theme <tên> | add word <từ> | add gif <url>");
        // /kickảo: tìm được qua tên + alias không dấu, role 0,
        // category "Giải trí", nhóm menu "hidden" (như gif/meme/pin).
        assert_eq!(find_command("kickảo").unwrap().name, "kickảo");
        assert_eq!(find_command("kickao").unwrap().name, "kickảo");
        assert_eq!(find_command("kickảo").unwrap().role, 0);
        assert_eq!(find_command("kickảo").unwrap().category, "Hành động");
        assert_eq!(find_command("kickảo").unwrap().usage, "kickảo @người");
        assert_eq!(
            menu_group_for_command(find_command("kickảo").unwrap()),
            Some("hidden")
        );
        // /chumo + /mo: tìm được, role 0, category "Tiện ích", nhóm
        // menu "public"; alias có dấu "chữmờ"/"mở" tra được như "hôn".
        assert_eq!(find_command("chumo").unwrap().role, 0);
        assert_eq!(find_command("chumo").unwrap().category, "Tiện ích");
        assert_eq!(find_command("chữmờ").unwrap().name, "chumo");
        assert_eq!(find_command("mo").unwrap().role, 0);
        assert_eq!(find_command("mo").unwrap().category, "Tiện ích");
        assert_eq!(find_command("mở").unwrap().name, "mo");
        assert_eq!(
            menu_group_for_command(find_command("chumo").unwrap()),
            Some("public")
        );
        assert_eq!(
            menu_group_for_command(find_command("mo").unwrap()),
            Some("public")
        );
        // /get: tìm được, role 0 (subcommand qr cho mọi người; subcommand
        // dis role 2 kiểm tra quyền trong handler), category "Tiện ích".
        assert_eq!(find_command("get").unwrap().role, 0);
        assert_eq!(find_command("get").unwrap().category, "Tiện ích");
        assert_eq!(
            find_command("get").unwrap().usage,
            "get dis [số_lượng] | get qr <chữ/link>"
        );
        // /xemtrom + /tuhuy (batch 4 bí thuật, worker w1): role 0,
        // category "Tiện ích" → nhóm menu "tools"; alias có dấu vẫn tra
        // được như "hôn" → "hon".
        assert_eq!(find_command("xemtrom").unwrap().role, 0);
        assert_eq!(find_command("xemtrom").unwrap().category, "Tiện ích");
        assert_eq!(find_command("xemtrộm").unwrap().name, "xemtrom");
        assert_eq!(find_command("tuhuy").unwrap().role, 0);
        assert_eq!(find_command("tuhuy").unwrap().category, "Tiện ích");
        assert_eq!(find_command("tựhủy").unwrap().name, "tuhuy");
    }

    #[test]
    fn normalize_folder_bo_dau_dung() {
        assert_eq!(normalize_folder("Hệ Thống"), "hethong");
        assert_eq!(normalize_folder("Tiện ích"), "tienich");
        assert_eq!(normalize_folder("Quản lý nhóm"), "quanlynhom");
        assert_eq!(normalize_folder("Nhạc"), "nhac");
        assert_eq!(normalize_folder("MyBot"), "mybot");
    }

    #[test]
    fn menu_group_dung_js_fallback() {
        let status = find_command("status").unwrap();
        assert_eq!(menu_group_for_command(status), Some("bot"));
        let menu = find_command("menu").unwrap();
        assert_eq!(menu_group_for_command(menu), None);
        assert_eq!(
            menu_group_for_command(find_command("scl").unwrap()),
            Some("music")
        );
        assert_eq!(
            menu_group_for_command(find_command("girl").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("gif").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("pin").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("meme").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("kickảo").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("ask").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("vẽ").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("giagiaitan").unwrap()),
            Some("hidden")
        );
        assert_eq!(
            menu_group_for_command(find_command("afk").unwrap()),
            Some("public")
        );
        assert_eq!(
            menu_group_for_command(find_command("mybank").unwrap()),
            Some("public")
        );
        assert_eq!(
            menu_group_for_command(find_command("add").unwrap()),
            Some("bot")
        );
        // /xemtrom + /tuhuy: category "Tiện ích" → fallback tools.
        assert_eq!(
            menu_group_for_command(find_command("xemtrom").unwrap()),
            Some("tools")
        );
        assert_eq!(
            menu_group_for_command(find_command("tuhuy").unwrap()),
            Some("tools")
        );
        assert_eq!(
            menu_group_for_command(find_command("caro").unwrap()),
            Some("game")
        );
        assert_eq!(
            menu_group_for_command(find_command("topchat").unwrap()),
            Some("tools")
        );
        assert_eq!(
            menu_group_for_command(find_command("welcome").unwrap()),
            Some("manager")
        );
        assert_eq!(
            menu_group_for_command(find_command("update").unwrap()),
            Some("admin")
        );
        assert_eq!(
            menu_group_for_command(find_command("style").unwrap()),
            Some("bot")
        );
    }

    #[test]
    fn collect_menu_groups_admin_thay_du_82_lenh() {
        // 83 lệnh trừ "menu" (menuGroupForCommand trả null) = 82.
        let groups = collect_menu_groups(true, false);
        let total: usize = groups.iter().map(|g| g.count).sum();
        assert_eq!(total, 82);
        let count = |slug: &str| {
            groups
                .iter()
                .find(|g| g.group.slug == slug)
                .map(|g| g.count)
                .unwrap_or(0)
        };
        assert_eq!(count("info"), 2);
        assert_eq!(count("public"), 10);
        assert_eq!(count("music"), 2);
        assert_eq!(count("game"), 5);
        assert_eq!(count("tools"), 7);
        assert_eq!(count("anti"), 24);
        assert_eq!(count("manager"), 3);
        assert_eq!(count("admin"), 8);
        assert_eq!(count("bot"), 8);
        assert_eq!(count("hidden"), 13);
        assert_eq!(count("test"), 0);
        // Người thường chỉ thấy lệnh role 0.
        let pub_groups = collect_menu_groups(false, false);
        let pub_total: usize = pub_groups.iter().map(|g| g.count).sum();
        assert!(pub_total < 82);
        assert!(pub_groups.iter().all(|g| g
            .commands
            .iter()
            .all(|c| c.role == 0)));
    }

    #[test]
    fn cmd_list_text_dung_format_js() {
        let text = cmd_list_text("/", true, false);
        assert!(text.starts_with("JOHNTRAN · COMMAND CENTER\n"));
        assert!(text.contains("📂 Anti · 24 lệnh · /anti"));
        assert!(text.contains("📂 Bot · 8 lệnh · /bot"));
        assert!(text.contains("📂 Tools · 7 lệnh · /tools"));
        assert!(text.ends_with("Tổng: 82 lệnh"));
    }

    #[test]
    fn cmd_folders_text_dung_format_js() {
        let text = cmd_folders_text("/", "JOHNTRAN", "1.0.0", true, false);
        assert!(text.contains("╭━━━〔 JOHNTRAN · TOÀN BỘ LỆNH 〕━━━╮"));
        assert!(text.contains("│ 11 thư mục · 82 lệnh"));
        assert!(text.contains("│ 〔🎵 Nhạc · 2〕"));
        assert!(text.contains(
            "│   • /scl <từ khóa | số thứ tự | next> — Tìm và tải nhạc từ SoundCloud"
        ));
        assert!(text.ends_with("JOHNTRAN · v1.0.0"));
    }

    #[test]
    fn cmd_info_text_dung_format_js() {
        let text = cmd_info_text("status", "/");
        assert!(text.contains("Tên: status"));
        assert!(text.contains("Nhóm menu: bot"));
        assert!(text.contains("Quyền: 0"));
        assert!(text.contains("Cú pháp: /status"));
        assert!(text.contains("Phiên bản: 2.1.0"));
        // "menu" không thuộc nhóm nào → JS in "null".
        assert!(cmd_info_text("menu", "/").contains("Nhóm menu: null"));
        assert_eq!(
            cmd_info_text("xyz-khong-co", "/"),
            "Không tìm thấy lệnh: xyz-khong-co"
        );
        assert_eq!(cmd_info_text("", "/"), "Dùng: /cmd info <tên lệnh>");
        // usage rỗng thì dùng tên lệnh (như JS `usage || name`).
        assert!(cmd_info_text("menu", "/").contains("Cú pháp: /menu"));
    }

    #[test]
    fn cmd_step_cac_nhanh() {
        // list / folders / info / help.
        match cmd_step(&args(&["list"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tổng: 82 lệnh")),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(&args(&["info", "lyric"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tên: lyric")),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(&[], "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("COMMAND CENTER")),
            other => panic!("sai bước: {other:?}"),
        }
        // load/reload/unload: kiểm tra guard đúng JS, cuối cùng báo
        // không hỗ trợ nạp/gỡ lúc chạy trong bản Rust — trỏ sang /update.
        match cmd_step(
            &args(&["load", "status"]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => {
                assert!(t.contains("không hỗ trợ nạp/gỡ lệnh lúc chạy"));
                assert!(t.contains("/update"));
            }
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["load", "xyz-khong-co"]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => {
                assert!(t.contains("không hỗ trợ nạp/gỡ lệnh lúc chạy"));
                assert!(t.contains("/update"));
            }
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["load", "all"]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => {
                assert!(t.contains("load all"));
                assert!(t.contains("/update"));
            }
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["reload", "all"]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => {
                assert!(t.contains("load all"));
                assert!(t.contains("/update"));
            }
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["load", ""]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => assert_eq!(t, "Dùng: /cmd load <tên file lệnh>"),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["unload", "xyz-khong-co"]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => {
                assert!(t.contains("không hỗ trợ nạp/gỡ lệnh lúc chạy"));
                assert!(t.contains("/update"));
            }
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(
            &args(&["unload", ""]),
            "/",
            "JOHNTRAN",
            "1.0.0",
            true,
            false,
        ) {
            AdminStep::Reply(t) => assert_eq!(t, "Dùng: /cmd unload <tên lệnh>"),
            other => panic!("sai bước: {other:?}"),
        }
        // /cmd info tìm được lệnh qua alias mới đăng ký.
        match cmd_step(&args(&["info", "help"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tên: menu")),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(&args(&["info", "music"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tên: scl")),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(&args(&["info", "nhac"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tên: scl")),
            other => panic!("sai bước: {other:?}"),
        }
        match cmd_step(&args(&["info", "info"]), "/", "JOHNTRAN", "1.0.0", true, false) {
            AdminStep::Reply(t) => assert!(t.contains("Tên: card")),
            other => panic!("sai bước: {other:?}"),
        }
    }

    // --- events ---

    #[test]
    fn events_chan_chat_rieng_va_the_trang_thai() {
        match events_step(false, "1", &thread_data(), &[], "/") {
            AdminStep::Reply(t) => assert_eq!(t, "Lệnh chỉ dùng trong nhóm."),
            other => panic!("sai bước: {other:?}"),
        }
        // Không args → thẻ trạng thái.
        match events_step(true, "1", &thread_data(), &[], "/") {
            AdminStep::RenderEventsStatusCard { spec } => {
                assert_eq!(spec["type"], "events");
                assert_eq!(spec["mode"], "status");
                assert_eq!(spec["events"].as_array().unwrap().len(), 4);
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Tên lạ cũng về thẻ trạng thái như JS.
        match events_step(true, "1", &thread_data(), &args(&["xyz"]), "/") {
            AdminStep::RenderEventsStatusCard { .. } => {}
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn events_bat_tat_dung_text_js() {
        match events_step(true, "1", &thread_data(), &args(&["welcome", "on"]), "/") {
            AdminStep::SetEventFlagThenReply {
                thread_id,
                field,
                enabled,
                text,
            } => {
                assert_eq!(thread_id, "1");
                assert_eq!(field, EventField::Welcome);
                assert!(enabled);
                assert_eq!(text, "Chào thành viên mới đã BẬT.");
            }
            other => panic!("sai bước: {other:?}"),
        }
        match events_step(true, "1", &thread_data(), &args(&["rank", "off"]), "/") {
            AdminStep::SetEventFlagThenReply { text, .. } => {
                assert_eq!(text, "Level / EXP theo tin nhắn đã TẮT.")
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Thiếu on/off → lỗi đúng câu JS.
        match events_step(true, "1", &thread_data(), &args(&["bye"]), "/") {
            AdminStep::Reply(t) => {
                assert_eq!(t, "Thiếu trạng thái. Dùng: /events bye on|off")
            }
            other => panic!("sai bước: {other:?}"),
        }
        // guard on/off → thẻ Anti-Guard, không phải text.
        match events_step(true, "1", &thread_data(), &args(&["guard", "on"]), "/") {
            AdminStep::SetEventFlagThenGuardNotice {
                thread_id,
                enabled,
            } => {
                assert_eq!(thread_id, "1");
                assert!(enabled);
            }
            other => panic!("sai bước: {other:?}"),
        }
        assert!(guard_notice_text(true).contains("Đã bật thành công chế độ Anti-Guard"));
        assert!(guard_notice_text(false).contains("Đã tắt thành công chế độ Anti-Guard"));
        assert_eq!(
            guard_notice_fallback_text(true),
            "ℹ️ THÔNG BÁO HỆ THỐNG\n✓ Đã bật thành công chế độ Anti-Guard cho nhóm!"
        );
        let spec = guard_notice_spec(true);
        assert_eq!(spec["chip"], "ANTI / ENABLED");
        assert_eq!(spec["sections"][0]["lines"][1], "Trạng thái: ĐANG BẬT");
    }

    #[test]
    fn events_guard_allow_host() {
        assert_eq!(
            normalize_guard_host("https://Example.COM/a/b"),
            "example.com"
        );
        assert_eq!(normalize_guard_host("api.example.com"), "api.example.com");
        let data = thread_data();
        match events_step(
            true,
            "1",
            &data,
            &args(&["guard", "allow", "https://Example.com/x"]),
            "/",
        ) {
            AdminStep::SetEventHostsThenReply {
                thread_id,
                hosts,
                text,
            } => {
                assert_eq!(thread_id, "1");
                assert_eq!(hosts, vec!["example.com".to_string()]);
                assert_eq!(text, "Đã cho phép host: example.com");
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Host đã có thì không trùng.
        let mut data2 = thread_data();
        data2.guard_allowed_hosts = Some(vec!["a.com".to_string()]);
        match events_step(true, "1", &data2, &args(&["guard", "allow", "a.com"]), "/") {
            AdminStep::SetEventHostsThenReply { hosts, .. } => {
                assert_eq!(hosts, vec!["a.com".to_string()])
            }
            other => panic!("sai bước: {other:?}"),
        }
        // allow không có host → thẻ danh sách host.
        match events_step(true, "1", &data2, &args(&["guard", "allow"]), "/") {
            AdminStep::RenderEventsHostsCard { spec } => {
                assert_eq!(spec["mode"], "hosts");
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Text fallback danh sách host đúng JS.
        assert!(events_hosts_text(&[], "/")
            .contains("Chưa thêm host nào. Bot đang dùng danh sách mặc định."));
        assert!(events_hosts_text(&["a.com".to_string()], "/")
            .contains("• a.com"));
        // Text trạng thái đúng JS.
        let text = events_status_text(&data2, "/");
        assert!(text.contains("Bật tắt: /events <tên> on|off"));
        assert!(text.contains("• Chào thành viên mới: TẮT ❌"));
    }

    #[test]
    fn event_flag_welcome_doc_ca_co_legacy() {
        // Record cũ chỉ có `welcome` (trước bản ghi đủ 3 cờ của
        // `/welcome on`): /events vẫn phải hiện BẬT như /welcome
        // (welcome_display_state) — không lệch cờ.
        let mut d = ThreadData::default();
        d.welcome = Some(true);
        assert!(event_flag(&d, EventField::Welcome));
        // event_welcome đã ghi thì ưu tiên nó, dù welcome cũ còn true.
        d.event_welcome = Some(false);
        assert!(!event_flag(&d, EventField::Welcome));
        // Cả hai chưa ghi → TẮT.
        let d2 = ThreadData::default();
        assert!(!event_flag(&d2, EventField::Welcome));
    }

    // --- admin command ---

    #[test]
    fn parse_admin_targets_uu_tien_mentions_va_loc_so() {
        assert_eq!(
            parse_admin_targets(&["111".to_string()], &args(&["add", "222"])),
            vec!["111".to_string()]
        );
        assert_eq!(
            parse_admin_targets(&[], &args(&["add", "111", "222,333", "abc", "12.5"])),
            vec!["111".to_string(), "222".to_string(), "333".to_string()]
        );
        assert!(parse_admin_targets(&[], &args(&["add"])).is_empty());
    }

    #[test]
    fn admin_add_rm_dung_logic_js() {
        let current = vec!["111".to_string()];
        // add không có target → lỗi.
        match admin_cmd_step(
            &args(&["add"]),
            &[],
            &current,
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::Reply(t) => assert!(t.contains("cần thêm làm admin bot")),
            other => panic!("sai bước: {other:?}"),
        }
        // add id đã có → không có id mới.
        match admin_cmd_step(
            &args(&["add", "111"]),
            &[],
            &current,
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::Reply(t) => assert_eq!(t, "Không có người dùng nào mới cần thêm."),
            other => panic!("sai bước: {other:?}"),
        }
        // add id mới → UpdateAdminList.
        match admin_cmd_step(
            &args(&["add", "222"]),
            &[],
            &current,
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::UpdateAdminList {
                list,
                key,
                updated,
                changed,
                action,
            } => {
                assert_eq!(list, AdminList::Admin);
                assert_eq!(key, "admin_bot");
                assert_eq!(updated, vec!["111".to_string(), "222".to_string()]);
                assert_eq!(changed, vec!["222".to_string()]);
                assert_eq!(action, AdminListAction::Added);
            }
            other => panic!("sai bước: {other:?}"),
        }
        // rm id không có trong danh sách → lỗi.
        match admin_cmd_step(
            &args(&["rm", "999"]),
            &[],
            &current,
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::Reply(t) => {
                assert_eq!(t, "Không có người dùng nào trong danh sách hiện tại.")
            }
            other => panic!("sai bước: {other:?}"),
        }
        // rm id có → UpdateAdminList removed.
        match admin_cmd_step(
            &args(&["rm", "111"]),
            &[],
            &current,
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::UpdateAdminList {
                updated, changed, ..
            } => {
                assert!(updated.is_empty());
                assert_eq!(changed, vec!["111".to_string()]);
            }
            other => panic!("sai bước: {other:?}"),
        }
        // sp dùng danh sách support.
        match admin_cmd_step(
            &args(&["sp", "555"]),
            &[],
            &[],
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::UpdateAdminList { list, key, .. } => {
                assert_eq!(list, AdminList::Support);
                assert_eq!(key, "support_bot");
            }
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn admin_list_help_va_toggle_co() {
        match admin_cmd_step(
            &args(&["list"]),
            &[],
            &["1".to_string()],
            &[],
            "1",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::RenderAdminListCard { admins, supports } => {
                assert_eq!(admins, vec!["1".to_string()]);
                assert!(supports.is_empty());
            }
            other => panic!("sai bước: {other:?}"),
        }
        // adminonly đảo cờ: đang tắt → bật.
        match admin_cmd_step(
            &args(&["adminonly"]),
            &[],
            &[],
            &[],
            "7",
            &thread_data(),
            "JOHNTRAN",
        ) {
            AdminStep::SetThreadBoolThenReply {
                thread_id,
                key,
                enabled,
                text,
            } => {
                assert_eq!(thread_id, "7");
                assert_eq!(key, "admin_only");
                assert!(enabled);
                assert_eq!(text, "Đã bật chế độ admin only.");
            }
            other => panic!("sai bước: {other:?}"),
        }
        // đang bật → tắt.
        let mut data = thread_data();
        data.box_only = Some(true);
        match admin_cmd_step(&args(&["boxonly"]), &[], &[], &[], "7", &data, "JOHNTRAN") {
            AdminStep::SetThreadBoolThenReply { key, text, .. } => {
                assert_eq!(key, "box_only");
                assert_eq!(text, "Đã tắt chế độ box only.");
            }
            other => panic!("sai bước: {other:?}"),
        }
        // Không action → thẻ hướng dẫn.
        match admin_cmd_step(&[], &[], &[], &[], "1", &thread_data(), "JOHNTRAN") {
            AdminStep::RenderAdminHelpCard { bot_name } => {
                assert_eq!(bot_name, "JOHNTRAN")
            }
            other => panic!("sai bước: {other:?}"),
        }
    }

    #[test]
    fn update_config_array_text_dung_js() {
        let yaml = "name_bot: \"BOT\"\nadmin_bot:\n  - \"111\"\n  - \"222\"\nsupport_bot:\n  - \"333\"\n";
        let out = update_config_array_text(yaml, "admin_bot", &["111".to_string()]);
        assert!(out.contains("admin_bot:\n  - \"111\"\n"));
        assert!(!out.contains("- \"222\""));
        assert!(out.contains("support_bot:\n  - \"333\"\n"));
        assert!(out.ends_with('\n'));
        // Mảng rỗng → chỉ còn dòng key.
        let out2 = update_config_array_text(yaml, "support_bot", &[]);
        assert!(out2.contains("support_bot:\n"));
        assert!(!out2.contains("- \"333\""));
        // Key không có → file nguyên vẹn.
        assert_eq!(
            update_config_array_text(yaml, "khong_co", &["1".to_string()]),
            yaml
        );
    }

    #[test]
    fn update_config_array_text_toml() {
        let toml = "name_bot = \"BOT\"\nadmin_bot = [\n  \"111\",\n  \"222\",\n]\nsupport_bot = [\"333\"]\n";
        let out = update_config_array_text(toml, "admin_bot", &["111".to_string()]);
        assert!(out.contains("admin_bot = [\"111\"]"));
        assert!(!out.contains("\"222\""));
        assert!(out.contains("support_bot = [\"333\"]"));
        assert!(out.ends_with('\n'));
        // Mảng một dòng + mảng rỗng.
        let out2 = update_config_array_text(
            "admin_bot = [\"111\", \"222\"]\n",
            "admin_bot",
            &["999".to_string()],
        );
        assert!(out2.contains("admin_bot = [\"999\"]"));
        let out3 = update_config_array_text(toml, "support_bot", &[]);
        assert!(out3.contains("support_bot = []"));
        assert!(!out3.contains("\"333\""));
        // Key không có → file nguyên vẹn.
        assert_eq!(
            update_config_array_text(toml, "khong_co", &["1".to_string()]),
            toml
        );
    }

    #[test]
    fn admin_card_spec_dung_js() {
        let entries = vec![
            AdminEntry {
                name: "An".to_string(),
                uid: "111".to_string(),
            },
            AdminEntry {
                name: "(Không rõ)".to_string(),
                uid: "222".to_string(),
            },
        ];
        let spec = admin_update_spec(
            AdminList::Admin,
            AdminListAction::Added,
            &entries,
            "JOHNTRAN",
        );
        assert_eq!(spec["type"], "admin");
        assert_eq!(spec["title"], "Đã thêm admin bot");
        assert_eq!(spec["subtitle"], "Số lượng: 2");
        assert_eq!(spec["fallback"]["theme"], "success");
        assert_eq!(spec["sections"][0]["title"], "DANH SÁCH ĐÃ THÊM");
        let fb = admin_update_fallback_text(
            AdminList::Admin,
            AdminListAction::Removed,
            &entries,
            "JOHNTRAN",
        );
        assert!(fb.contains("Đã gỡ admin bot"));
        assert!(fb.contains("An — 111"));
        // Thẻ danh sách: subtitle card dùng "  ·  ", fallback dùng " • ".
        let list_spec = admin_list_spec(&entries, &[], "JOHNTRAN");
        assert_eq!(list_spec["subtitle"], "Admin: 2  ·  Support: 0");
        assert_eq!(list_spec["fallback"]["subtitle"], "Admin: 2 • Support: 0");
        assert_eq!(
            list_spec["sections"][1]["items"][0]["name"],
            "Không có support nào"
        );
        let help = admin_help_spec("JOHNTRAN");
        assert_eq!(help["title"], "QUẢN LÝ ADMIN BOT");
        assert_eq!(help["sections"][0]["items"].as_array().unwrap().len(), 8);
        assert!(admin_help_fallback_text("JOHNTRAN").contains("admin list — Xem danh sách"));
    }
}
