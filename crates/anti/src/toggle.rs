//! Planner cho 22 lệnh toggle anti — port y hệt `runAntiToggle` trong
//! `src/application/moderation/antiToggle.js` (đường fallback, tức hành vi
//! quan sát được: câu trả lời, thứ tự kiểm tra, điều kiện chặn).
//!
//! Crate này thuần logic, không gọi Zalo API hay store trực tiếp: caller
//! (router) cung cấp đầu vào đã tra cứu (`is_admin`: uid có trong
//! `config.admin_bot`, `bot_role` qua `getBotGroupRole`, `has_ai_key` từ
//! env `OPENAI_API_KEY`/`ANTINUDE_OPENAI_API_KEY`, `enabled_before` từ
//! ThreadData) rồi áp dụng kết quả `Save` vào `ThreadStore::set_data`.

use crate::features::AntiFeature;

/// Vai trò của tài khoản bot trong nhóm (kết quả `getBotGroupRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotRole {
    /// Trưởng nhóm.
    Owner,
    /// Phó nhóm.
    Deputy,
    /// Thành viên thường.
    Member,
    /// Chưa xác minh được.
    Unknown,
}

impl BotRole {
    /// Chuỗi role như JS nội suy vào câu cảnh báo (`role=...`).
    pub fn as_str(self) -> &'static str {
        match self {
            BotRole::Owner => "owner",
            BotRole::Deputy => "deputy",
            BotRole::Member => "member",
            BotRole::Unknown => "unknown",
        }
    }

    /// Bot có quyền QTV (trưởng/phó nhóm) hay không.
    pub fn is_privileged(self) -> bool {
        matches!(self, BotRole::Owner | BotRole::Deputy)
    }
}

/// Một id Zalo trong JSON có khớp uid mục tiêu không — so sánh cả chuỗi
/// lẫn số (`as_u64`/`as_i64`), vì `getmg-v2` trả `creatorId`/`adminIds`
/// lúc chuỗi lúc số. Port `String(id) === uid` của JS
/// (`core/runtime/botGroupKey.js`): chỉ so `.as_str()` sẽ bỏ qua id số
/// và kết luận sai bot chưa có QTV.
pub fn json_id_matches(v: &serde_json::Value, target: &str) -> bool {
    if v.as_str() == Some(target) {
        return true;
    }
    if let Some(n) = v.as_u64() {
        return n.to_string() == target;
    }
    if let Some(n) = v.as_i64() {
        return n.to_string() == target;
    }
    false
}

/// Một field id trong JSON có giá trị rỗng hay không: chuỗi rỗng → rỗng,
/// số (kể cả 0) → có giá trị, còn lại → rỗng.
pub fn json_id_nonempty(v: Option<&serde_json::Value>) -> bool {
    match v {
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(serde_json::Value::Number(_)) => true,
        _ => false,
    }
}

/// Vai trò của tài khoản bot trong nhóm — port `classifyBotGroupRole`
/// trong `core/runtime/botGroupKey.js` (cây `c3e94d38^`): creator khớp
/// uid → Owner; trong `adminIds` (chuỗi/số) hoặc `admins` (chuỗi/số
/// hoặc object có `id`/`uid`) → Deputy; creator + danh sách admin đều
/// có mà không khớp → Member; thiếu dữ liệu → Unknown. Hàm dùng chung
/// cho cả router (lệnh toggle, `/anti`, `/bot status`) và listen
/// (pipeline thực thi `enforce_anti`) để hai đường không lệch nhau nữa.
pub fn bot_role_of(info: Option<&serde_json::Value>, bot_uid: &str) -> BotRole {
    let Some(info) = info else {
        return BotRole::Unknown;
    };
    let creator = info.get("creatorId");
    let admins = info.get("adminIds").and_then(|v| v.as_array());
    let admins_obj = info.get("admins").and_then(|v| v.as_array());
    if let Some(c) = creator {
        if json_id_nonempty(Some(c)) && json_id_matches(c, bot_uid) {
            return BotRole::Owner;
        }
    }
    if let Some(list) = admins {
        if list.iter().any(|x| json_id_matches(x, bot_uid)) {
            return BotRole::Deputy;
        }
    }
    if let Some(list) = admins_obj {
        if list.iter().any(|x| {
            json_id_matches(x, bot_uid)
                || x.get("id").is_some_and(|id| json_id_matches(id, bot_uid))
                || x.get("uid").is_some_and(|id| json_id_matches(id, bot_uid))
        }) {
            return BotRole::Deputy;
        }
    }
    if json_id_nonempty(creator) && (admins.is_some() || admins_obj.is_some()) {
        return BotRole::Member;
    }
    BotRole::Unknown
}

/// Đầu vào cho một lần chạy lệnh toggle. `mode` là args[0] thô của người
/// dùng (có thể rỗng); hàm tự trim + lowercase y hệt JS.
#[derive(Debug, Clone)]
pub struct ToggleInput<'a> {
    /// Tin nhắn có phải trong nhóm Zalo không.
    pub is_group: bool,
    /// Người gọi có phải admin bot (uid trong `config.admin_bot`) không.
    /// Chỉ admin bot mới được ĐỔI trạng thái on/off; xem trạng thái thì
    /// ai cũng xem được.
    pub is_admin: bool,
    /// Vai trò của tài khoản bot trong nhóm.
    pub bot_role: BotRole,
    /// Đã cấu hình key AI quét ảnh chưa.
    pub has_ai_key: bool,
    /// Prefix lệnh của bot (vd "/").
    pub prefix: &'a str,
    /// args[0] thô (vd "on", "off", "").
    pub mode: &'a str,
    /// Cờ của tính năng này hiện có đang BẬT không.
    pub enabled_before: bool,
}

/// Thẻ thông báo sau khi đổi cờ — dữ liệu cho `sendAntiToggleNotice` của JS:
/// vẽ Canvas "card" với các trường này, lỗi thì gửi `fallback()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToggleNotice {
    /// Nhãn thẻ, vd "Anti-Link".
    pub label: &'static str,
    /// Trạng thái mới.
    pub enabled: bool,
    /// Mô tả chi tiết của tính năng.
    pub detail: &'static str,
}

impl ToggleNotice {
    pub fn new(feature: &AntiFeature, enabled: bool) -> Self {
        ToggleNotice {
            label: feature.card_label,
            enabled,
            detail: feature.detail,
        }
    }

    /// Dòng subtitle của thẻ: "✓ Đã bật thành công chế độ Anti-Link cho nhóm!"
    pub fn text(&self) -> String {
        format!(
            "✓ Đã {} thành công chế độ {} cho nhóm!",
            if self.enabled { "bật" } else { "tắt" },
            self.label
        )
    }

    /// Text dự phòng khi Canvas lỗi: "ℹ️ THÔNG BÁO HỆ THỐNG\n✓ Đã bật ...".
    pub fn fallback(&self) -> String {
        format!("ℹ️ THÔNG BÁO HỆ THỐNG\n{}", self.text())
    }

    /// Chip trên thẻ Canvas.
    pub fn chip(&self) -> &'static str {
        if self.enabled {
            "ANTI / ENABLED"
        } else {
            "ANTI / DISABLED"
        }
    }

    /// Dòng trạng thái trong section "CẬP NHẬT BẢO VỆ NHÓM".
    pub fn status_line(&self) -> &'static str {
        if self.enabled {
            "Trạng thái: ĐANG BẬT"
        } else {
            "Trạng thái: ĐANG TẮT"
        }
    }
}

/// Kết quả lập kế hoạch cho một lần chạy lệnh toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleOutcome {
    /// Chỉ gửi text trả lời, không lưu gì.
    Send(String),
    /// Lưu cờ mới rồi gửi thẻ thông báo.
    Save {
        /// Key cờ trong ThreadData (vd "anti_link").
        key: &'static str,
        /// Giá trị mới.
        enabled: bool,
        /// Thẻ thông báo để gửi.
        notice: ToggleNotice,
    },
}

/// Lập kế hoạch cho lệnh toggle, giữ nguyên thứ tự kiểm tra của JS
/// trừ một chỗ đã sửa (xem dưới): nhóm → xem trạng thái (không mode,
/// mọi thành viên đều xem được) → mode hợp lệ → admin bot (chỉ khi ĐỔI
/// trạng thái on/off) → bot có QTV (khi bật) → key AI (antinude/antisex)
/// → lưu + thông báo.
///
/// Sửa so với JS: JS kiểm tra QTV box TRƯỚC cả xem trạng thái, nên
/// thành viên thường gõ `/antilink` (không mode) chỉ để xem trạng thái
/// cũng bị chặn "Chỉ trưởng nhóm...". Registry ghi role 0 cho mọi lệnh
/// toggle và menu hiện lệnh cho mọi người, nên xem trạng thái không
/// cần QTV; chỉ đổi on/off mới cần — và từ 2026-12-03 chỉ admin bot
/// (uid trong `config.admin_bot`) mới được đổi, QTV nhóm không còn đủ.
/// Câu từ chối là câu chuẩn của bot (`ROLE_DENIED` trong router).
pub fn plan_toggle(feature: &AntiFeature, input: &ToggleInput<'_>) -> ToggleOutcome {
    if !input.is_group {
        return ToggleOutcome::Send(
            "⚠️ Lệnh này chỉ sử dụng được trong nhóm Zalo.".to_string(),
        );
    }

    let mode = input.mode.trim().to_lowercase();
    if mode.is_empty() {
        // Chỉ xem trạng thái: không cần admin bot (registry ghi role 0,
        // menu hiện lệnh cho mọi người).
        let mut text = format!(
            "👑 QTV BOX — {}\nTrạng thái: {}\nCách dùng: {}{}",
            feature.label,
            if input.enabled_before {
                "ĐANG BẬT ✅"
            } else {
                "ĐANG TẮT ⛔"
            },
            input.prefix,
            feature.usage
        );
        // JS: nếu cờ đang BẬT mà bot không có QTV thì cảnh báo thêm.
        if input.enabled_before && input.bot_role == BotRole::Member {
            text.push_str(&format!(
                "\n⚠️ Cấu hình vẫn đang BẬT nhưng tài khoản bot hiện không có QTV (role={}). Anti đang tạm ngừng xử lý; hãy cấp bot làm phó nhóm rồi kiểm tra lại.",
                input.bot_role.as_str()
            ));
        }
        return ToggleOutcome::Send(text);
    }

    if mode != "on" && mode != "off" {
        return ToggleOutcome::Send(format!(
            "⚠️ Cách dùng: {}{}",
            input.prefix, feature.usage
        ));
    }

    // Chỉ ĐỔI trạng thái (on/off) mới cần admin bot (QTV nhóm không đủ).
    // Câu từ chối phải khớp câu chuẩn ROLE_DENIED của router.
    if !input.is_admin {
        return ToggleOutcome::Send(
            "🚫 Bạn không có quyền sử dụng lệnh này.".to_string(),
        );
    }

    let enabled = mode == "on";

    // Fail closed: bật mà bot không có QTV thì từ chối, không báo thành công giả.
    if enabled && !input.bot_role.is_privileged() {
        return ToggleOutcome::Send(format!(
            "⛔ Không thể bật {}: tài khoản bot chưa có quyền QTV trong nhóm. Hãy thêm bot làm phó nhóm (QTV), sau đó bật lại lệnh.",
            feature.card_label
        ));
    }

    // antinude/antisex cần key AI mới bật được.
    if enabled
        && (feature.name == "antinude" || feature.name == "antisex")
        && !input.has_ai_key
    {
        return ToggleOutcome::Send(
            "⚠️ Chưa cấu hình OPENAI_API_KEY nên chưa thể bật AI quét ảnh.\nHãy thêm OPENAI_API_KEY vào Environment Variables rồi khởi động lại bot."
                .to_string(),
        );
    }

    ToggleOutcome::Save {
        key: feature.key,
        enabled,
        notice: ToggleNotice::new(feature, enabled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::feature;

    fn input() -> ToggleInput<'static> {
        ToggleInput {
            is_group: true,
            is_admin: true,
            bot_role: BotRole::Deputy,
            has_ai_key: false,
            prefix: "/",
            mode: "",
            enabled_before: false,
        }
    }

    #[test]
    fn chi_trong_nhom() {
        let mut inp = input();
        inp.is_group = false;
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send("⚠️ Lệnh này chỉ sử dụng được trong nhóm Zalo.".into())
        );
    }

    #[test]
    fn chi_admin_bot_moi_doi_trang_thai() {
        let mut inp = input();
        inp.is_admin = false;
        inp.mode = "on";
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send("🚫 Bạn không có quyền sử dụng lệnh này.".into())
        );
    }

    #[test]
    fn tat_cung_can_admin_bot() {
        let mut inp = input();
        inp.is_admin = false;
        inp.mode = "off";
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send("🚫 Bạn không có quyền sử dụng lệnh này.".into())
        );
    }

    #[test]
    fn xem_trang_thai_khong_can_admin_bot() {
        let mut inp = input();
        inp.is_admin = false;
        inp.mode = "";
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send(
                "👑 QTV BOX — chặn liên kết mạng\nTrạng thái: ĐANG TẮT ⛔\nCách dùng: /antilink [on/off]"
                    .into()
            )
        );
    }

    #[test]
    fn xem_trang_thai_tat() {
        let out = plan_toggle(feature("antilink").unwrap(), &input());
        assert_eq!(
            out,
            ToggleOutcome::Send(
                "👑 QTV BOX — chặn liên kết mạng\nTrạng thái: ĐANG TẮT ⛔\nCách dùng: /antilink [on/off]"
                    .into()
            )
        );
    }

    #[test]
    fn xem_trang_thai_bat_kem_canh_bao_bot_khong_qtv() {
        let mut inp = input();
        inp.enabled_before = true;
        inp.bot_role = BotRole::Member;
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        let ToggleOutcome::Send(text) = out else {
            panic!("mong đợi Send");
        };
        assert!(text.contains("ĐANG BẬT ✅"));
        assert!(text.contains("role=member"));
        assert!(text.contains("Anti đang tạm ngừng xử lý"));
    }

    #[test]
    fn mode_la_bao_usage() {
        let mut inp = input();
        inp.mode = "maybe";
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send("⚠️ Cách dùng: /antilink [on/off]".into())
        );
    }

    #[test]
    fn bat_can_bot_qtv() {
        let mut inp = input();
        inp.mode = "ON";
        inp.bot_role = BotRole::Member;
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send(
                "⛔ Không thể bật Anti-Link: tài khoản bot chưa có quyền QTV trong nhóm. Hãy thêm bot làm phó nhóm (QTV), sau đó bật lại lệnh."
                    .into()
            )
        );
    }

    #[test]
    fn bat_thanh_cong() {
        let mut inp = input();
        inp.mode = "on";
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        match out {
            ToggleOutcome::Save {
                key,
                enabled,
                notice,
            } => {
                assert_eq!(key, "anti_link");
                assert!(enabled);
                assert_eq!(
                    notice.text(),
                    "✓ Đã bật thành công chế độ Anti-Link cho nhóm!"
                );
                assert_eq!(notice.chip(), "ANTI / ENABLED");
                assert_eq!(notice.status_line(), "Trạng thái: ĐANG BẬT");
                assert!(notice
                    .fallback()
                    .starts_with("ℹ️ THÔNG BÁO HỆ THỐNG\n✓ Đã bật"));
            }
            other => panic!("mong đợi Save, got {other:?}"),
        }
    }

    #[test]
    fn tat_luon_duoc_phep_du_bot_khong_qtv() {
        let mut inp = input();
        inp.mode = "off";
        inp.bot_role = BotRole::Member;
        let out = plan_toggle(feature("antilink").unwrap(), &inp);
        match out {
            ToggleOutcome::Save {
                enabled, notice, ..
            } => {
                assert!(!enabled);
                assert_eq!(
                    notice.text(),
                    "✓ Đã tắt thành công chế độ Anti-Link cho nhóm!"
                );
                assert_eq!(notice.chip(), "ANTI / DISABLED");
            }
            other => panic!("mong đợi Save, got {other:?}"),
        }
    }

    #[test]
    fn antinude_can_key_ai() {
        let mut inp = input();
        inp.mode = "on";
        let out = plan_toggle(feature("antinude").unwrap(), &inp);
        assert_eq!(
            out,
            ToggleOutcome::Send(
                "⚠️ Chưa cấu hình OPENAI_API_KEY nên chưa thể bật AI quét ảnh.\nHãy thêm OPENAI_API_KEY vào Environment Variables rồi khởi động lại bot."
                    .into()
            )
        );
    }

    #[test]
    fn antinude_co_key_ai_luu_chung_key_anti_nude() {
        let mut inp = input();
        inp.mode = "on";
        inp.has_ai_key = true;
        let out = plan_toggle(feature("antisex").unwrap(), &inp);
        match out {
            ToggleOutcome::Save { key, enabled, .. } => {
                assert_eq!(key, "anti_nude");
                assert!(enabled);
            }
            other => panic!("mong đợi Save, got {other:?}"),
        }
    }

    #[test]
    fn bot_role_of_nhan_ca_id_so_nhu_js() {
        // getmg-v2 trả creatorId/adminIds lúc chuỗi lúc số — JS ép
        // String(...) nên nhận cả hai; bản listen cũ chỉ so .as_str()
        // nên id số luôn ra Unknown và anti bị bỏ qua (bot-chua-co-qtv).
        let info_num = serde_json::json!({"creatorId": 111, "adminIds": [222, 333]});
        assert_eq!(bot_role_of(Some(&info_num), "111"), BotRole::Owner);
        assert_eq!(bot_role_of(Some(&info_num), "222"), BotRole::Deputy);
        assert_eq!(bot_role_of(Some(&info_num), "999"), BotRole::Member);
        // Mảng object `admins` với id/uid số hoặc chuỗi.
        let info_obj =
            serde_json::json!({"creatorId": "111", "admins": [{"id": 222}, {"uid": "333"}]});
        assert_eq!(bot_role_of(Some(&info_obj), "222"), BotRole::Deputy);
        assert_eq!(bot_role_of(Some(&info_obj), "333"), BotRole::Deputy);
        // Chuỗi như cũ vẫn đúng.
        let info_str = serde_json::json!({"creatorId": "111", "adminIds": ["222"]});
        assert_eq!(bot_role_of(Some(&info_str), "111"), BotRole::Owner);
        assert_eq!(bot_role_of(Some(&info_str), "222"), BotRole::Deputy);
        assert_eq!(bot_role_of(None, "111"), BotRole::Unknown);
        // creatorId số 0 vẫn là id có giá trị (không rơi về Unknown).
        let info_zero = serde_json::json!({"creatorId": 0, "adminIds": []});
        assert_eq!(bot_role_of(Some(&info_zero), "0"), BotRole::Owner);
    }
}
