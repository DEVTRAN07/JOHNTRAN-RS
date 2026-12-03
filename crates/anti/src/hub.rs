//! Lệnh hub `anti` — port `module.exports.run`, `sendAntiMenu`,
//! `buildAntiMenuText` và `ANTI_MENU_ITEMS` trong `plugins/commands/anti.js`.
//!
//! Hub chỉ nhận 3 action ngắn: `link` → `anti_link`, `undo` → `anti_undo`,
//! `spam` → `anti_spam`. Không có args (`/anti` trần) thì router vẽ ảnh
//! bảng Bảo vệ nhóm (Canvas "anti-panel"). Action/mode sai (vd `/anti on`,
//! `/anti xyz`) thì chỉ trả text hướng dẫn ngắn `HUB_USAGE` — không hiện
//! ảnh, không hiện menu cũ. Phần thực thi kiểm tra/xóa/kick tin vi phạm
//! (`handleAntiEvent`) là phase sau, không thuộc đợt toggle này.

use crate::toggle::{BotRole, ToggleNotice, ToggleOutcome};

/// Một mục trong menu bảo vệ nhóm (bản `ANTI_MENU_ITEMS` của JS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuItem {
    /// Key cờ trong ThreadData.
    pub key: &'static str,
    /// Nhãn ngắn trên menu, vd "Chặn tất cả liên kết".
    pub label: &'static str,
    /// Nhãn ngắn gọn vẽ trên thẻ Canvas, vd "Chặn link" (như ảnh mẫu).
    pub short: &'static str,
    /// Mô tả ngắn.
    pub detail: &'static str,
    /// Lệnh toggle tương ứng, vd "/antilink".
    pub command: &'static str,
    /// Alias hiển thị (vd "/antinude"), rỗng nếu không có.
    pub alias: &'static str,
    /// Icon trên thẻ Canvas.
    pub icon: &'static str,
    /// Màu (tone) trên thẻ Canvas.
    pub tone: &'static str,
}

/// Text hướng dẫn ngắn khi gõ `/anti` sai cú pháp (vd `/anti on`,
/// `/anti xyz`): không hiện ảnh cũng không hiện menu cũ, chỉ 1 dòng này.
/// 3 shortcut hợp lệ giữ nguyên: link|undo|spam + on|off.
pub const HUB_USAGE: &str = "Dùng /anti để xem bảng bảo vệ nhóm. Bật/tắt nhanh: /anti link on|off, /anti undo on|off, /anti spam on|off.";

/// Tag nhỏ dưới tên chức năng trên thẻ Canvas: ưu tiên `detail`,
/// dài quá 40 ký tự thì dùng lệnh toggle cho gọn (vd "/antijoin").
pub fn display_tag(item: &MenuItem) -> &'static str {
    if item.detail.chars().count() <= 40 {
        item.detail
    } else {
        item.command
    }
}

/// Đủ 21 mục menu (21 key cờ phân biệt; `anti_nude` dùng lệnh `/antisex`
/// với alias `/antinude`).
pub static MENU_ITEMS: [MenuItem; 21] = [
    MenuItem {
        key: "anti_card",
        label: "Chặn gửi danh thiếp",
        short: "Chặn card",
        detail: "Chặn chia sẻ hồ sơ",
        command: "/anticard",
        alias: "",
        icon: "ID",
        tone: "#138fe5",
    },
    MenuItem {
        key: "anti_doodle",
        label: "Chặn doodle",
        short: "Chặn doodle",
        detail: "Chặn nét vẽ / bản vẽ",
        command: "/antidoodle",
        alias: "",
        icon: "✎",
        tone: "#a94ce5",
    },
    MenuItem {
        key: "anti_file",
        label: "Chặn tập tin",
        short: "Chặn file",
        detail: "Chặn tệp đính kèm",
        command: "/antifile",
        alias: "",
        icon: "FILE",
        tone: "#f18b1c",
    },
    MenuItem {
        key: "anti_gif",
        label: "Chặn GIF",
        short: "Chặn GIF",
        detail: "Chặn ảnh động",
        command: "/antigif",
        alias: "",
        icon: "GIF",
        tone: "#08aeba",
    },
    MenuItem {
        key: "anti_danger_link",
        label: "Chặn link mời nhóm",
        short: "Chặn mời bot",
        detail: "Chặn link mời nhóm Zalo khác",
        command: "/antiinvite",
        alias: "",
        icon: "INV",
        tone: "#138fe5",
    },
    MenuItem {
        key: "anti_join",
        label: "Chặn spam vào nhóm",
        short: "Chặn vào lại",
        detail: "3 lần tái tham gia bị cảnh cáo; lần tiếp theo sẽ kick",
        command: "/antijoin",
        alias: "",
        icon: "JOIN",
        tone: "#e83f9e",
    },
    MenuItem {
        key: "anti_link",
        label: "Chặn tất cả liên kết",
        short: "Chặn link",
        detail: "Chặn mọi URL",
        command: "/antilink",
        alias: "",
        icon: "URL",
        tone: "#08aeba",
    },
    MenuItem {
        key: "anti_location",
        label: "Chặn vị trí",
        short: "Chặn vị trí",
        detail: "Chặn chia sẻ bản đồ / tọa độ",
        command: "/antilocation",
        alias: "",
        icon: "MAP",
        tone: "#4d9c77",
    },
    MenuItem {
        key: "anti_other",
        label: "Chặn payload lỗi",
        short: "Chặn bug lặt vặt",
        detail: "Chặn payload unknown / error",
        command: "/antiother",
        alias: "",
        icon: "BUG",
        tone: "#e4b91e",
    },
    MenuItem {
        key: "anti_photo",
        label: "Chặn hình ảnh",
        short: "Chặn ảnh",
        detail: "Chặn ảnh được gửi vào nhóm",
        command: "/antiphoto",
        alias: "",
        icon: "IMG",
        tone: "#e83f9e",
    },
    MenuItem {
        key: "anti_qr",
        label: "Chặn mã QR",
        short: "Chặn mã QR",
        detail: "Giải mã QR trong ảnh thường và chặn payload QR",
        command: "/antiqr",
        alias: "",
        icon: "QR",
        tone: "#a94ce5",
    },
    MenuItem {
        key: "anti_reaction",
        label: "Chống spam cảm xúc",
        short: "Chặn spam thả cảm xúc",
        detail: "3 cảnh cáo, lần 4 kick",
        command: "/antireaction",
        alias: "",
        icon: "❤",
        tone: "#e83f9e",
    },
    MenuItem {
        key: "anti_nude",
        label: "Chặn nội dung 18+",
        short: "Chặn nội dung nhạy cảm",
        detail: "3 cảnh cáo, lần 4 kick",
        command: "/antisex",
        alias: "/antinude",
        icon: "18+",
        tone: "#e83f9e",
    },
    MenuItem {
        key: "anti_spam",
        label: "Chặn spam tin nhắn",
        short: "Chặn spam",
        detail: "Hơn 5 tin chữ / 5 giây",
        command: "/antispam",
        alias: "",
        icon: "SP",
        tone: "#e4b91e",
    },
    MenuItem {
        key: "anti_sticker",
        label: "Chặn mọi sticker",
        short: "Chặn sticker",
        detail: "Không cho gửi sticker",
        command: "/antistk",
        alias: "",
        icon: "ST",
        tone: "#f18b1c",
    },
    MenuItem {
        key: "anti_sticker_spam",
        label: "Chặn spam sticker",
        short: "Chặn sticker lag",
        detail: "Hơn 5 sticker / 4 giây",
        command: "/antistklag",
        alias: "",
        icon: "LAG",
        tone: "#f18b1c",
    },
    MenuItem {
        key: "anti_taghide",
        label: "Chặn nhắc tên ẩn",
        short: "Chặn tag ẩn",
        detail: "Chặn mention ẩn / sai vị trí",
        command: "/antitaghide",
        alias: "",
        icon: "TAG",
        tone: "#138fe5",
    },
    MenuItem {
        key: "anti_video",
        label: "Chặn video",
        short: "Chặn video",
        detail: "Chặn video clip",
        command: "/antivideo",
        alias: "",
        icon: "VID",
        tone: "#08aeba",
    },
    MenuItem {
        key: "anti_voice",
        label: "Chặn tin nhắn thoại",
        short: "Chặn voice",
        detail: "Chặn voice",
        command: "/antivoice",
        alias: "",
        icon: "VOX",
        tone: "#a94ce5",
    },
    MenuItem {
        key: "anti_word",
        label: "Chặn từ ngữ thô tục",
        short: "Chặn từ cấm",
        detail: "Danh sách từ cấm tiếng Việt",
        command: "/antiword",
        alias: "",
        icon: "TXT",
        tone: "#e83f9e",
    },
    MenuItem {
        key: "anti_undo",
        label: "Chống thu hồi tin nhắn",
        short: "Chặn ghost",
        detail: "Khôi phục nội dung đã thu hồi",
        command: "/antirecall",
        alias: "",
        icon: "↶",
        tone: "#a94ce5",
    },
];

/// Nhãn + mô tả cho thẻ thông báo của hub (map `notices` trong `anti.js`).
fn hub_notice(key: &str, enabled: bool) -> ToggleNotice {
    let (label, detail) = match key {
        "anti_link" => ("Anti-Link", "Chặn mọi URL được gửi trong nhóm."),
        "anti_undo" => (
            "Anti-Recall",
            "Lưu và khôi phục nội dung khi thành viên thu hồi tin nhắn.",
        ),
        "anti_spam" => (
            "Anti-Spam",
            "Phát hiện và xử lý tin nhắn văn bản gửi dồn dập.",
        ),
        _ => ("Anti", "Thiết lập bảo vệ nhóm đã được cập nhật."),
    };
    ToggleNotice {
        label,
        enabled,
        detail,
    }
}

/// Map action ngắn của hub sang key cờ: link → anti_link, undo → anti_undo,
/// spam → anti_spam. Action khác → `None` (router hiện hướng dẫn ngắn).
pub fn hub_key(action: &str) -> Option<&'static str> {
    match action.trim().to_lowercase().as_str() {
        "link" => Some("anti_link"),
        "undo" => Some("anti_undo"),
        "spam" => Some("anti_spam"),
        _ => None,
    }
}

/// Đầu vào cho lệnh hub `anti`. `action` là args[0], `mode` là args[1] thô.
#[derive(Debug, Clone)]
pub struct HubInput<'a> {
    /// Tin nhắn có phải trong nhóm Zalo không.
    pub is_group: bool,
    /// Người gọi có phải admin bot (uid trong `config.admin_bot`) không.
    /// Chỉ admin bot mới được ĐỔI trạng thái (on/off hoặc đảo khi không
    /// mode); xem menu thì ai cũng xem được.
    pub is_admin: bool,
    /// Vai trò của tài khoản bot trong nhóm.
    pub bot_role: BotRole,
    /// args[0] thô (vd "link", "").
    pub action: &'a str,
    /// args[1] thô (vd "on", "off", "").
    pub mode: &'a str,
    /// Cờ đích hiện có đang BẬT không (để đảo khi không có mode).
    pub enabled_before: bool,
}

/// Kết quả lập kế hoạch cho lệnh hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubOutcome {
    /// Chỉ gửi text trả lời, không lưu gì.
    Send(String),
    /// Hiện menu bảo vệ nhóm (Canvas, lỗi thì gửi text `build_menu_text`).
    ShowMenu,
    /// Lưu cờ mới rồi gửi thẻ thông báo (cùng dạng `ToggleOutcome::Save`).
    Save {
        /// Key cờ trong ThreadData.
        key: &'static str,
        /// Giá trị mới.
        enabled: bool,
        /// Thẻ thông báo để gửi.
        notice: ToggleNotice,
    },
}

impl From<ToggleOutcome> for HubOutcome {
    fn from(out: ToggleOutcome) -> Self {
        match out {
            ToggleOutcome::Send(text) => HubOutcome::Send(text),
            ToggleOutcome::Save {
                key,
                enabled,
                notice,
            } => HubOutcome::Save {
                key,
                enabled,
                notice,
            },
        }
    }
}

/// Lập kế hoạch cho lệnh hub, giữ nguyên logic `module.exports.run` của JS:
/// không phải nhóm → câu riêng; action rỗng → menu (router vẽ ảnh bảng);
/// action/mode không hợp lệ → text hướng dẫn ngắn, KHÔNG hiện menu;
/// không phải admin bot → từ chối bằng câu chuẩn ROLE_DENIED; không mode
/// thì đảo trạng thái; bật mà bot không có QTV thì từ chối; lưu cờ rồi
/// gửi thẻ thông báo.
pub fn plan_hub(input: &HubInput<'_>) -> HubOutcome {
    if !input.is_group {
        return HubOutcome::Send(
            "Lệnh này chỉ có thể được sử dụng trong nhóm chat.".to_string(),
        );
    }
    if input.action.trim().is_empty() {
        return HubOutcome::ShowMenu;
    }
    let Some(key) = hub_key(input.action) else {
        return HubOutcome::Send(HUB_USAGE.to_string());
    };
    let mode = input.mode.trim().to_lowercase();
    if !mode.is_empty() && mode != "on" && mode != "off" {
        return HubOutcome::Send(HUB_USAGE.to_string());
    }
    // Chỉ ĐỔI trạng thái mới cần admin bot (QTV nhóm không đủ).
    // Câu từ chối phải khớp câu chuẩn ROLE_DENIED của router.
    if !input.is_admin {
        return HubOutcome::Send(
            "🚫 Bạn không có quyền sử dụng lệnh này.".to_string(),
        );
    }
    let enabled = match mode.as_str() {
        "on" => true,
        "off" => false,
        _ => !input.enabled_before,
    };
    if enabled && !input.bot_role.is_privileged() {
        return HubOutcome::Send(
            "⛔ Không thể bật Anti: tài khoản bot chưa có quyền QTV trong nhóm. Hãy thêm bot làm phó nhóm rồi bật lại."
                .to_string(),
        );
    }
    HubOutcome::Save {
        key,
        enabled,
        notice: hub_notice(key, enabled),
    }
}

/// Text menu bảo vệ nhóm — port y hệt `buildAntiMenuText` của JS.
/// `is_enabled` tra trạng thái từng key cờ; `prefix` là prefix lệnh (vd "/").
pub fn build_menu_text(is_enabled: &dyn Fn(&str) -> bool, prefix: &str) -> String {
    let mut lines: Vec<String> = vec![
        "🛡️ BẢO VỆ NHÓM · TRẠNG THÁI HIỆN TẠI".to_string(),
        "━━━━━━━━━━━━━━━━━━".to_string(),
    ];
    for item in MENU_ITEMS {
        let enabled = is_enabled(item.key);
        lines.push(format!(
            "{} {}: {}",
            if enabled { "🟢" } else { "⚪" },
            item.label,
            if enabled { "ĐANG BẬT" } else { "ĐANG TẮT" }
        ));
    }
    lines.push("━━━━━━━━━━━━━━━━━━".to_string());
    lines.push("👑 CHỈ ADMIN BOT ĐƯỢC BẬT TẮT".to_string());
    lines.push("Cách dùng các lệnh:".to_string());
    for item in MENU_ITEMS {
        let alias = if item.alias.is_empty() {
            String::new()
        } else {
            format!("  (alias: {} on|off)", item.alias)
        };
        lines.push(format!(
            "• {}{} on|off{}",
            prefix,
            item.command.trim_start_matches('/'),
            alias
        ));
    }
    lines.push(format!("Ví dụ: {prefix}antinude on"));
    lines.push("Gõ /anti để xem lại bảng bảo vệ nhóm.".to_string());
    lines.join("\n")
}

/// Dòng ghi chú QTV của bot trên menu Canvas (trong `sendAntiMenu` của JS).
pub fn bot_role_notice(bot_role: BotRole) -> &'static str {
    match bot_role {
        BotRole::Owner | BotRole::Deputy => {
            "✅ TÀI KHOẢN BOT ĐÃ CÓ QTV — Anti đang đủ điều kiện hoạt động."
        }
        BotRole::Member => {
            "⛔ BOT CHƯA CÓ QTV — Anti đang tạm ngừng xử lý. Hãy thêm bot làm phó nhóm."
        }
        BotRole::Unknown => {
            "⚠️ CHƯA XÁC MINH ĐƯỢC QTV CỦA BOT — Anti đang tạm ngừng xử lý."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn input() -> HubInput<'static> {
        HubInput {
            is_group: true,
            is_admin: true,
            bot_role: BotRole::Deputy,
            action: "link",
            mode: "",
            enabled_before: false,
        }
    }

    #[test]
    fn du_21_muc_menu() {
        assert_eq!(MENU_ITEMS.len(), 21);
        let keys: HashSet<&str> = MENU_ITEMS.iter().map(|i| i.key).collect();
        assert_eq!(keys.len(), 21);
    }

    #[test]
    fn hub_key_chi_nhan_3_action() {
        assert_eq!(hub_key("link"), Some("anti_link"));
        assert_eq!(hub_key("UNDO"), Some("anti_undo"));
        assert_eq!(hub_key(" spam "), Some("anti_spam"));
        assert_eq!(hub_key(""), None);
        assert_eq!(hub_key("nude"), None);
    }

    #[test]
    fn khong_phai_nhom() {
        let mut inp = input();
        inp.is_group = false;
        assert_eq!(
            plan_hub(&inp),
            HubOutcome::Send("Lệnh này chỉ có thể được sử dụng trong nhóm chat.".into())
        );
    }

    #[test]
    fn action_rong_hien_menu_action_la_hien_huong_dan() {
        let mut inp = input();
        inp.action = "";
        assert_eq!(plan_hub(&inp), HubOutcome::ShowMenu);
        // "/anti on": "on" không phải action hợp lệ → chỉ hướng dẫn ngắn,
        // không hiện ảnh cũng không hiện menu cũ.
        inp.action = "on";
        assert_eq!(plan_hub(&inp), HubOutcome::Send(HUB_USAGE.to_string()));
        inp.action = "nude";
        assert_eq!(plan_hub(&inp), HubOutcome::Send(HUB_USAGE.to_string()));
    }

    #[test]
    fn mode_la_hien_huong_dan() {
        let mut inp = input();
        inp.mode = "maybe";
        assert_eq!(plan_hub(&inp), HubOutcome::Send(HUB_USAGE.to_string()));
    }

    #[test]
    fn tag_duoi_dung_detail_ngan_lenh_khi_dai() {
        assert_eq!(display_tag(&MENU_ITEMS[0]), "Chặn chia sẻ hồ sơ");
        // detail của anti_join (54 ký tự) và anti_qr (46 ký tự) quá dài
        // nên tag dùng lệnh toggle cho gọn.
        let join = MENU_ITEMS.iter().find(|i| i.key == "anti_join").unwrap();
        assert_eq!(display_tag(join), "/antijoin");
        let qr = MENU_ITEMS.iter().find(|i| i.key == "anti_qr").unwrap();
        assert_eq!(display_tag(qr), "/antiqr");
    }

    #[test]
    fn chi_admin_bot() {
        let mut inp = input();
        inp.is_admin = false;
        assert_eq!(
            plan_hub(&inp),
            HubOutcome::Send("🚫 Bạn không có quyền sử dụng lệnh này.".into())
        );
    }

    #[test]
    fn khong_mode_thi_dao_trang_thai() {
        let mut inp = input();
        inp.action = "undo";
        assert!(matches!(
            plan_hub(&inp),
            HubOutcome::Save {
                key: "anti_undo",
                enabled: true,
                ..
            }
        ));
        inp.enabled_before = true;
        assert!(matches!(
            plan_hub(&inp),
            HubOutcome::Save {
                key: "anti_undo",
                enabled: false,
                ..
            }
        ));
    }

    #[test]
    fn bat_can_bot_qtv() {
        let mut inp = input();
        inp.bot_role = BotRole::Member;
        assert_eq!(
            plan_hub(&inp),
            HubOutcome::Send(
                "⛔ Không thể bật Anti: tài khoản bot chưa có quyền QTV trong nhóm. Hãy thêm bot làm phó nhóm rồi bật lại."
                    .into()
            )
        );
    }

    #[test]
    fn luu_kem_nhan_hub() {
        let mut inp = input();
        inp.action = "spam";
        inp.mode = "on";
        match plan_hub(&inp) {
            HubOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                assert_eq!(key, "anti_spam");
                assert!(enabled);
                assert_eq!(notice.label, "Anti-Spam");
                assert_eq!(
                    notice.text(),
                    "✓ Đã bật thành công chế độ Anti-Spam cho nhóm!"
                );
            }
            other => panic!("mong đợi Save, got {other:?}"),
        }
    }

    #[test]
    fn menu_text_giong_js() {
        let text = build_menu_text(&|key| key == "anti_link", "/");
        assert!(text.starts_with("🛡️ BẢO VỆ NHÓM · TRẠNG THÁI HIỆN TẠI\n━━━━━━━━━━━━━━━━━━\n"));
        assert!(text.contains("🟢 Chặn tất cả liên kết: ĐANG BẬT"));
        assert!(text.contains("⚪ Chống thu hồi tin nhắn: ĐANG TẮT"));
        assert!(text.contains("• /antisex on|off  (alias: /antinude on|off)"));
        assert!(text.contains("• /antirecall on|off"));
        assert!(text.contains("Ví dụ: /antinude on"));
        assert!(text.contains("Gõ /anti để xem lại bảng bảo vệ nhóm."));
    }

    #[test]
    fn ghi_chu_qtv_theo_role() {
        assert!(bot_role_notice(BotRole::Owner).starts_with("✅"));
        assert!(bot_role_notice(BotRole::Deputy).starts_with("✅"));
        assert!(bot_role_notice(BotRole::Member).starts_with("⛔"));
        assert!(bot_role_notice(BotRole::Unknown).starts_with("⚠️"));
    }
}
