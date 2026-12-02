//! /đoạtxá — đoạt xá trong-bot (standalone, KHÔNG gắn game /tt).
//!
//! Bot KHÔNG đổi được tên/avatar Zalo thật của ai — lệnh này chỉ lưu
//! trạng thái hoán đổi theo nhóm rồi bot xưng hô/tag 2 người như đã
//! hoán đổi trong các trả lời của bot (qua helper [`swapped_display_name`]
//! nối vào lớp tag trung tâm ở listen.rs), hết 1 giờ tự trả lại.
//!
//! Lưu trữ: 2 field mới trên [`store::ThreadData`] (như /afk) —
//! `doatxa: Option<DoatxaState>` (1 cặp/nhóm) +
//! `doatxa_cooldowns: HashMap<uid, last_ms>` (mỗi người đoạt 1 lần/ngày).
//! Không file data riêng, không chạm dữ liệu /tt.
//!
//! Mọi kết quả (thành công / từ chối / xem trạng thái / hướng dẫn) đều
//! ra THẺ CANVAS (spec `"type": "doatxa"` ở canvas/render.rs), không
//! text trơn; tag + JOHNTRAN do listen.rs gắn thêm như mọi lệnh khác.

use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{DoatxaState, ThreadData};

/// Thời gian đoạt xá có hiệu lực: 1 giờ.
pub const POSSESS_MS: i64 = 3_600_000;
/// Cooldown mỗi người đoạt: 1 lần/ngày (24 giờ).
pub const COOLDOWN_MS: i64 = 86_400_000;

/// Mili-giây epoch hiện tại.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Lý do từ chối đoạt xá — router vẽ thành thẻ, không text trơn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoatxaReject {
    /// Đoạt chính mình.
    SelfTarget,
    /// 1 trong 2 đang ở trong 1 vụ đoạt xá khác (còn hiệu lực) — kèm
    /// tên người đang bận để thẻ báo rõ.
    Busy { name: String },
    /// Người đoạt đã đoạt trong 24h qua — kèm số mili-giây còn phải chờ.
    Cooldown { remaining_ms: i64 },
    /// Người bị đoạt không có trong nhóm (không đọc được hồ sơ / không
    /// phải thành viên nhóm).
    NotInGroup,
}

impl DoatxaReject {
    /// Tiêu đề + dòng giải thích để vẽ thẻ từ chối.
    pub fn card_text(&self) -> (String, String) {
        match self {
            DoatxaReject::SelfTarget => (
                "KHÔNG ĐOẠT ĐƯỢC CHÍNH MÌNH".to_string(),
                "Bạn không thể đoạt xá chính mình — hãy tag một người khác trong nhóm.".to_string(),
            ),
            DoatxaReject::Busy { name } => (
                "ĐANG BỊ CHIẾM XÁC".to_string(),
                format!("{name} đang ở trong một vụ đoạt xá khác (đang đoạt hoặc đang bị đoạt). Hãy đợi hết 1 giờ rồi thử lại."),
            ),
            DoatxaReject::Cooldown { remaining_ms } => (
                "HẾT LƯỢT ĐOẠT XÁ HÔM NAY".to_string(),
                format!(
                    "Mỗi người chỉ đoạt xá 1 lần/ngày. Bạn còn phải đợi {} nữa mới đoạt tiếp được.",
                    fmt_remaining(*remaining_ms)
                ),
            ),
            DoatxaReject::NotInGroup => (
                "KHÔNG TÌM THẤY NGƯỜI NÀY".to_string(),
                "Người bị đoạt không có trong nhóm (hoặc không đọc được hồ sơ). Hãy tag một thành viên trong nhóm.".to_string(),
            ),
        }
    }
}

/// "59 phút" / "23 giờ 12 phút" / "30 giây" — còn lại bao lâu.
pub fn fmt_remaining(ms: i64) -> String {
    if ms <= 0 {
        return "0 giây".to_string();
    }
    let secs = ms.div_euclid(1000);
    if secs < 60 {
        return format!("{secs} giây");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins} phút");
    }
    let hours = mins / 60;
    let rest = mins % 60;
    if rest == 0 {
        format!("{hours} giờ")
    } else {
        format!("{hours} giờ {rest} phút")
    }
}

/// Vụ đoạt xá đang còn hiệu lực trong nhóm (None = không có / đã hết
/// hạn). Hết giờ tự trả lại: chỉ cần kiểm tra expiry mỗi khi tra cứu,
/// không cần scheduler.
pub fn active_state(data: &ThreadData, now: i64) -> Option<&DoatxaState> {
    data.doatxa.as_ref().filter(|st| now < st.expires_ms)
}

/// Xóa vụ đoạt xá đã hết hạn khỏi ThreadData (để lần đọc sau sạch).
/// Trả true nếu đã xóa — router ghi lại store khi đó.
pub fn prune_expired(data: &mut ThreadData, now: i64) -> bool {
    if data.doatxa.as_ref().is_some_and(|st| now >= st.expires_ms) {
        data.doatxa = None;
        true
    } else {
        false
    }
}

/// Tên hiển thị đã hoán đổi của 1 uid trong nhóm: người đoạt mang tên
/// người bị đoạt và ngược lại; người ngoài vụ thì giữ tên của mình.
/// Dùng tên đã lưu lúc đoạt (không tra lại API) nên rẻ (<1ms).
/// Đây là helper nối vào lớp tag trung tâm (listen.rs) + reply của
/// chính lệnh này.
pub fn swapped_display_name(data: &ThreadData, uid: &str, own_name: &str, now: i64) -> String {
    match active_state(data, now) {
        Some(st) if uid == st.possessor_uid => display_or_uid(&st.victim_name, &st.victim_uid),
        Some(st) if uid == st.victim_uid => {
            display_or_uid(&st.possessor_name, &st.possessor_uid)
        }
        _ => own_name.to_string(),
    }
}

/// UID đối tác hoán đổi của 1 uid (None = uid không ở trong vụ đoạt xá
/// đang hiệu lực). Dùng khi cần tag đúng "thân xác" thay vì linh hồn.
pub fn resolve_swapped_uid(data: &ThreadData, uid: &str, now: i64) -> Option<String> {
    match active_state(data, now) {
        Some(st) if uid == st.possessor_uid => Some(st.victim_uid.clone()),
        Some(st) if uid == st.victim_uid => Some(st.possessor_uid.clone()),
        _ => None,
    }
}

fn display_or_uid(name: &str, uid: &str) -> String {
    if name.trim().is_empty() {
        uid.to_string()
    } else {
        name.trim().to_string()
    }
}

/// Thử đoạt xá: kiểm tra tự đoạt → bận → cooldown, rồi ghi trạng thái
/// mới (1 giờ) + mốc cooldown vào `data`. Lỗi không đổi `data`.
pub fn try_possess(
    data: &mut ThreadData,
    possessor_uid: &str,
    possessor_name: &str,
    victim_uid: &str,
    victim_name: &str,
    now: i64,
) -> Result<DoatxaState, DoatxaReject> {
    if possessor_uid == victim_uid {
        return Err(DoatxaReject::SelfTarget);
    }
    if let Some(st) = active_state(data, now) {
        // Nhóm đã có 1 vụ đoạt xá đang hiệu lực — chỉ 1 cặp/nhóm, bất kể
        // người mới có liên quan tới vụ cũ hay không. Tên người bận báo
        // theo bên liên quan (ưu tiên người đoạt của vụ cũ).
        let busy = if possessor_uid == st.possessor_uid
            || victim_uid == st.possessor_uid
            || possessor_uid == st.victim_uid
            || victim_uid == st.victim_uid
        {
            if possessor_uid == st.possessor_uid || victim_uid == st.possessor_uid {
                display_or_uid(&st.possessor_name, &st.possessor_uid)
            } else {
                display_or_uid(&st.victim_name, &st.victim_uid)
            }
        } else {
            display_or_uid(&st.possessor_name, &st.possessor_uid)
        };
        return Err(DoatxaReject::Busy { name: busy });
    }
    if let Some(map) = data.doatxa_cooldowns.as_ref() {
        if let Some(last) = map.get(possessor_uid) {
            let elapsed = now - *last;
            if elapsed < COOLDOWN_MS {
                return Err(DoatxaReject::Cooldown {
                    remaining_ms: COOLDOWN_MS - elapsed,
                });
            }
        }
    }
    let state = DoatxaState {
        possessor_uid: possessor_uid.to_string(),
        possessor_name: display_or_uid(possessor_name, possessor_uid),
        victim_uid: victim_uid.to_string(),
        victim_name: display_or_uid(victim_name, victim_uid),
        started_ms: now,
        expires_ms: now + POSSESS_MS,
    };
    data.doatxa = Some(state.clone());
    data.doatxa_cooldowns
        .get_or_insert_with(Default::default)
        .insert(possessor_uid.to_string(), now);
    Ok(state)
}

// ---------------------------------------------------------------------------
// Spec thẻ Canvas "doatxa" (canvas/render.rs vẽ, theme Aurora)
// ---------------------------------------------------------------------------

/// Thẻ đoạt xá thành công: 2 người đã hoán đổi (tên + avatar local nếu
/// lấy được; đường dẫn rỗng → renderer vẽ monogram).
pub fn success_spec(
    st: &DoatxaState,
    possessor_avatar_path: &str,
    victim_avatar_path: &str,
) -> Value {
    json!({
        "type": "doatxa",
        "mode": "success",
        "title": "ĐOẠT XÁ THÀNH CÔNG",
        "subtitle": format!("{} đã đoạt xá {} — hai người đã hoán đổi thân xác trong 1 giờ", st.possessor_name, st.victim_name),
        "possessorName": st.possessor_name,
        "victimName": st.victim_name,
        "possessorAvatarPath": possessor_avatar_path,
        "victimAvatarPath": victim_avatar_path,
        "lines": [
            format!("Linh hồn: {} → nhập vào thân xác {}", st.possessor_name, st.victim_name),
            format!("Từ giờ bot sẽ gọi {} là “{}” và {} là “{}”", st.possessor_name, st.victim_name, st.victim_name, st.possessor_name),
        ],
        "footer": format!("Hết hạn lúc {} (giờ Việt Nam) — hết giờ tự trả lại", crate::newcmds::fmt_hcm_time(st.expires_ms)),
    })
}

/// Thẻ từ chối (mọi lý do đều ra card, không text trơn).
pub fn reject_spec(reason: &DoatxaReject) -> Value {
    let (title, body) = reason.card_text();
    json!({
        "type": "doatxa",
        "mode": "reject",
        "title": title,
        "subtitle": body,
        "possessorName": "",
        "victimName": "",
        "possessorAvatarPath": "",
        "victimAvatarPath": "",
        "lines": ["Gõ /đoạtxá @người để đoạt xá một thành viên khác trong nhóm."],
        "footer": "Mỗi người chỉ đoạt xá 1 lần/ngày · Hiệu lực 1 giờ",
    })
}

/// Thẻ trạng thái khi gõ /đoạtxá trần mà nhóm đang có vụ đoạt xá.
pub fn status_spec(st: &DoatxaState, now: i64) -> Value {
    json!({
        "type": "doatxa",
        "mode": "status",
        "title": "ĐANG ĐOẠT XÁ",
        "subtitle": format!("{} đang ở trong thân xác {}", st.possessor_name, st.victim_name),
        "possessorName": st.possessor_name,
        "victimName": st.victim_name,
        "possessorAvatarPath": "",
        "victimAvatarPath": "",
        "lines": [
            format!("Linh hồn: {} · Thân xác: {}", st.possessor_name, st.victim_name),
            format!("Còn lại: {}", fmt_remaining(st.expires_ms - now)),
        ],
        "footer": format!("Hết hạn lúc {} (giờ Việt Nam) — hết giờ tự trả lại", crate::newcmds::fmt_hcm_time(st.expires_ms)),
    })
}

/// Thẻ hướng dẫn khi gõ /đoạtxá trần mà nhóm chưa có vụ đoạt xá nào.
pub fn usage_spec() -> Value {
    json!({
        "type": "doatxa",
        "mode": "usage",
        "title": "ĐOẠT XÁ",
        "subtitle": "Hoán đổi thân xác với một thành viên trong nhóm — bot sẽ xưng hô/tag hai người như đã đổi chỗ trong 1 giờ.",
        "possessorName": "",
        "victimName": "",
        "possessorAvatarPath": "",
        "victimAvatarPath": "",
        "lines": [
            "Cách dùng: /đoạtxá @người  (hoặc reply tin của người đó rồi gõ /đoạtxá)",
            "Bot không đổi được tên/avatar Zalo thật — chỉ hoán đổi cách bot xưng hô và tag hai người.",
            "Mỗi người chỉ đoạt xá 1 lần/ngày · Hiệu lực 1 giờ, hết giờ tự trả lại.",
        ],
        "footer": "Ví dụ: /đoạtxá @Minh Anh",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> ThreadData {
        ThreadData::default()
    }

    #[test]
    fn doatxa_tao_trang_thai_1_gio() {
        let mut d = data();
        let now = 1_700_000_000_000;
        let st = try_possess(&mut d, "111", "An", "222", "Bình", now).unwrap();
        assert_eq!(st.possessor_uid, "111");
        assert_eq!(st.victim_uid, "222");
        assert_eq!(st.expires_ms, now + POSSESS_MS);
        assert_eq!(active_state(&d, now).unwrap().victim_name, "Bình");
        // Helper hoán đổi: An mang tên Bình, Bình mang tên An.
        assert_eq!(swapped_display_name(&d, "111", "An", now), "Bình");
        assert_eq!(swapped_display_name(&d, "222", "Bình", now), "An");
        assert_eq!(swapped_display_name(&d, "333", "Chi", now), "Chi");
        assert_eq!(resolve_swapped_uid(&d, "111", now).as_deref(), Some("222"));
        assert_eq!(resolve_swapped_uid(&d, "222", now).as_deref(), Some("111"));
        assert_eq!(resolve_swapped_uid(&d, "333", now), None);
    }

    #[test]
    fn doatxa_het_han_tu_tra_lai() {
        let mut d = data();
        let now = 1_700_000_000_000;
        try_possess(&mut d, "111", "An", "222", "Bình", now).unwrap();
        // Trước hạn 1ms vẫn còn; đúng hạn thì trả lại.
        assert!(active_state(&d, now + POSSESS_MS - 1).is_some());
        assert!(active_state(&d, now + POSSESS_MS).is_none());
        assert_eq!(swapped_display_name(&d, "111", "An", now + POSSESS_MS), "An");
        assert_eq!(resolve_swapped_uid(&d, "111", now + POSSESS_MS), None);
        // prune xóa trạng thái hết hạn khỏi store.
        assert!(prune_expired(&mut d, now + POSSESS_MS));
        assert!(d.doatxa.is_none());
        assert!(!prune_expired(&mut d, now + POSSESS_MS));
    }

    #[test]
    fn doatxa_cooldown_1_lan_moi_ngay() {
        let mut d = data();
        let now = 1_700_000_000_000;
        try_possess(&mut d, "111", "An", "222", "Bình", now).unwrap();
        // Hết vụ đầu (1 giờ) nhưng chưa hết ngày → vẫn bị cooldown.
        let later = now + POSSESS_MS + 1000;
        assert!(prune_expired(&mut d, later));
        let err = try_possess(&mut d, "111", "An", "333", "Chi", later).unwrap_err();
        assert!(matches!(err, DoatxaReject::Cooldown { .. }));
        if let DoatxaReject::Cooldown { remaining_ms } = err {
            assert!(remaining_ms > 0 && remaining_ms < COOLDOWN_MS);
        }
        // Đúng 24h sau lần đoạt đầu thì được đoạt lại.
        let next_day = now + COOLDOWN_MS;
        assert!(try_possess(&mut d, "111", "An", "333", "Chi", next_day).is_ok());
        // Người khác không bị cooldown của An.
        let mut d2 = data();
        try_possess(&mut d2, "111", "An", "222", "Bình", now).unwrap();
        assert!(try_possess(&mut d2, "999", "Dũng", "888", "Hà", now + 1000).is_err());
    }

    #[test]
    fn doatxa_tu_choi_tu_doat() {
        let mut d = data();
        let err = try_possess(&mut d, "111", "An", "111", "An", 1_700_000_000_000).unwrap_err();
        assert_eq!(err, DoatxaReject::SelfTarget);
        assert!(d.doatxa.is_none());
        let (title, _) = err.card_text();
        assert!(title.contains("CHÍNH MÌNH"));
    }

    #[test]
    fn doatxa_tu_choi_khi_1_trong_2_dang_bi_doat() {
        let mut d = data();
        let now = 1_700_000_000_000;
        try_possess(&mut d, "111", "An", "222", "Bình", now).unwrap();
        // Người đoạt (An) đoạt tiếp người khác → bận.
        let e1 = try_possess(&mut d, "111", "An", "333", "Chi", now + 1000).unwrap_err();
        assert!(matches!(e1, DoatxaReject::Busy { .. }));
        // Người bị đoạt (Bình) đi đoạt người khác → bận.
        let e2 = try_possess(&mut d, "222", "Bình", "333", "Chi", now + 1000).unwrap_err();
        assert!(matches!(e2, DoatxaReject::Busy { .. }));
        // Người ngoài đoạt Bình (đang bị đoạt) → bận.
        let e3 = try_possess(&mut d, "444", "Dũng", "222", "Bình", now + 1000).unwrap_err();
        assert!(matches!(e3, DoatxaReject::Busy { .. }));
        // Hết hạn thì 2 người cũ được đoạt lại (trừ cooldown của An).
        let later = now + POSSESS_MS + 1000;
        assert!(prune_expired(&mut d, later));
        assert!(try_possess(&mut d, "222", "Bình", "333", "Chi", later).is_ok());
    }

    #[test]
    fn doatxa_spec_co_du_truong_ve() {
        let mut d = data();
        let st = try_possess(&mut d, "111", "An", "222", "Bình", 1_700_000_000_000).unwrap();
        let spec = success_spec(&st, "/tmp/a.jpg", "");
        assert_eq!(spec["type"], "doatxa");
        assert_eq!(spec["mode"], "success");
        assert_eq!(spec["possessorName"], "An");
        assert_eq!(spec["victimName"], "Bình");
        let rej = reject_spec(&DoatxaReject::SelfTarget);
        assert_eq!(rej["mode"], "reject");
        let usage = usage_spec();
        assert_eq!(usage["mode"], "usage");
    }
}
