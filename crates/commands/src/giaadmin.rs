//! Lệnh /giảadmin — huy hiệu "Quản trị viên" GIẢ (chỉ hiển thị).
//!
//! | Lệnh      | Alias      | Role | Cooldown | Nguồn |
//! |-----------|------------|------|----------|-------|
//! | giảadmin  | giaadmin   | 0    | 2s       | Trạng thái lưu trong `ThreadData.fake_admin` của nhóm (JsonStore) |
//!
//! - `/giảadmin @người` → gắn cho người đó huy hiệu "Quản trị viên"
//!   GIẢ trong 1 giờ (ghi đè người đang mang, nếu có).
//! - `/giảadmin off` → gỡ huy hiệu sớm.
//! - `/giảadmin` (không args) → xem ai đang mang huy hiệu (thẻ trạng
//!   thái) hoặc thẻ hướng dẫn khi không có ai.
//!
//! RÀNG BUỘC TRUNG THỰC (cứng): huy hiệu này CHỈ ĐỂ HIỂN THỊ CHO VUI.
//! Bot không thể đổi quyền admin thật trên Zalo, và người mang huy hiệu
//! giả KHÔNG dùng được bất kỳ lệnh admin thật nào (/bot on/off, toggle
//! anti, /delmsg hàng loạt, ...). Mọi thẻ/caption đều ghi rõ "GIẢ".
//! Không một check quyền nào trong repo được đọc trạng thái này:
//! `is_admin`/`is_support` (config), `requester_role`,
//! `group_admin_state` (thông tin nhóm Zalo) và `role` trong
//! `COMMAND_REGISTRY` đều không chạm `ThreadData.fake_admin` — field
//! này chỉ được đọc bởi code trong file này và bởi
//! `Router::with_fake_admin_badge` (chỉ để chèn dòng huy hiệu lên đầu
//! caption các câu trả lời của bot cho người đang mang huy hiệu).
//!
//! Quy tắc bot THUẦN CARD CANVAS: lệnh trả thẻ Canvas `media-card`
//! (theme Aurora, không ảnh — huy hiệu ♛ vẽ trong vòng tròn, như thẻ
//! AFK); chỉ câu lỗi/hướng dẫn mới là text ngắn 1 dòng. Caption do
//! router/listen.rs gắn tag + JOHNTRAN lên đầu như mọi lệnh khác.
//!
//! Hết hạn: 1 giờ, tính lười lúc đọc (`now_ms >= until_ms` → coi như
//! không có); lần chạy /giảadmin tiếp theo dọn hẳn record hết hạn.

use crate::newcmds::{fmt_hcm_time, media_card_spec};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{FakeAdminState, ThreadData};

pub const GIAADMIN_ALIASES: &[&str] = &["giaadmin"];
pub const GIAADMIN_ROLE: u8 = 0;
pub const GIAADMIN_USAGE: &str =
    "Dùng: /giảadmin @người — gắn huy hiệu Quản trị viên (GIẢ) trong 1 giờ\nGỡ sớm: /giảadmin off";

/// Thời hạn huy hiệu giả: 1 giờ (mili-giây).
pub const GIAADMIN_DURATION_MS: i64 = 60 * 60 * 1000;

/// Dòng huy hiệu gắn lên đầu caption các câu trả lời của bot cho người
/// đang mang huy hiệu giả (router chèn sau dòng JOHNTRAN — xem
/// `Router::with_fake_admin_badge`). Đây là text thuần gửi qua Zalo
/// nên giữ emoji 👑 (khác chữ trong thẻ Canvas vốn phải qua
/// `sanitize_glyphs`).
pub const FAKE_ADMIN_BADGE_LINE: &str = "👑 Quản trị viên (GIẢ)";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn display_name(name: &str, uid: &str) -> String {
    if name.trim().is_empty() {
        uid.to_string()
    } else {
        name.trim().to_string()
    }
}

/// Huy hiệu còn hạn không (hết hạn lười: `now >= until` → hết).
pub fn fake_admin_active(st: &FakeAdminState) -> bool {
    !st.uid.is_empty() && now_ms() < st.until_ms
}

/// Nhóm có người đang mang huy hiệu giả còn hạn không.
pub fn fake_admin_active_in(data: &ThreadData) -> bool {
    data.fake_admin.as_ref().is_some_and(fake_admin_active)
}

/// Gắn huy hiệu giả cho `(uid, name)` — ghi đè người đang mang (nếu
/// có). Trả state vừa ghi.
pub fn fake_admin_set(data: &mut ThreadData, uid: &str, name: &str) -> FakeAdminState {
    let now = now_ms();
    let st = FakeAdminState {
        uid: uid.to_string(),
        name: display_name(name, uid),
        since_ms: now,
        until_ms: now + GIAADMIN_DURATION_MS,
    };
    data.fake_admin = Some(st.clone());
    st
}

/// Gỡ huy hiệu giả (trả true nếu trước đó có người đang mang — kể cả
/// huy hiệu đã hết hạn).
pub fn fake_admin_clear(data: &mut ThreadData) -> bool {
    data.fake_admin.take().is_some()
}

/// Dọn huy hiệu giả đã hết hạn (trả true nếu có dọn — router ghi lại
/// store khi hàm này trả true).
pub fn fake_admin_prune_expired(data: &mut ThreadData) -> bool {
    if data
        .fake_admin
        .as_ref()
        .is_some_and(|st| !fake_admin_active(st))
    {
        data.fake_admin = None;
        true
    } else {
        false
    }
}

/// Spec thẻ `media-card` cho /giảadmin (không ảnh — huy hiệu ♛ vẽ
/// trong vòng tròn qua field `emblem`, như thẻ AFK vẽ "AFK").
/// `mode` = "set" (vừa gắn), "status" (đang mang), "off" (vừa gỡ),
/// "none" (gỡ khi không có ai), "usage" (hướng dẫn).
pub fn giaadmin_card_spec(st: Option<&FakeAdminState>, mode: &str) -> Value {
    let mut spec = match (mode, st) {
        (_, Some(s)) => {
            let (title, subtitle, source, footer) = match mode {
                "off" => (
                    format!("{} đã mất huy hiệu", s.name),
                    "Huy hiệu Quản trị viên (GIẢ) đã được gỡ — trở lại là thành viên thường.".to_string(),
                    "GIẢ ADMIN".to_string(),
                    "Gõ /giảadmin @người để gắn lại (hiệu lực 1 giờ).".to_string(),
                ),
                "status" => (
                    format!("{} là Quản trị viên", s.name),
                    "Huy hiệu GIẢ — chỉ để hiển thị cho vui, KHÔNG phải admin thật. Người này vẫn không dùng được lệnh admin (/bot on/off, /delmsg, toggle anti…).".to_string(),
                    "GIẢ ADMIN · 1 GIỜ".to_string(),
                    format!("Hết hạn lúc {} · Gõ /giảadmin off để gỡ sớm", fmt_hcm_time(s.until_ms)),
                ),
                _ => (
                    format!("{} là Quản trị viên", s.name),
                    "Huy hiệu GIẢ — chỉ để hiển thị cho vui, KHÔNG phải admin thật. Người này vẫn không dùng được lệnh admin (/bot on/off, /delmsg, toggle anti…).".to_string(),
                    "GIẢ ADMIN · 1 GIỜ".to_string(),
                    format!("Hết hạn lúc {} · Gõ /giảadmin off để gỡ sớm", fmt_hcm_time(s.until_ms)),
                ),
            };
            media_card_spec(&title, &subtitle, None, &source, &footer)
        }
        _ => {
            let (title, subtitle) = match mode {
                "none" => (
                    "Không ai mang huy hiệu giả".to_string(),
                    "Gõ /giảadmin @người để gắn huy hiệu Quản trị viên (GIẢ) trong 1 giờ — chỉ để hiển thị cho vui, không cấp quyền thật.".to_string(),
                ),
                _ => (
                    "Gắn huy hiệu Quản trị viên (GIẢ)".to_string(),
                    "Tag 1 người để gắn huy hiệu trong 1 giờ. Huy hiệu chỉ để hiển thị cho vui — người mang KHÔNG dùng được lệnh admin thật.".to_string(),
                ),
            };
            media_card_spec(&title, &subtitle, None, "GIẢ ADMIN", GIAADMIN_USAGE)
        }
    };
    // Huy hiệu ♛ trong vòng tròn giữa thẻ (renderer sanitize 👑 → ♛;
    // không có field này thì media-card vẽ "AFK" như thẻ /afk).
    spec["emblem"] = json!("👑");
    spec
}

/// Xử lý args của /giảadmin trên ThreadData đã đọc. Trả (spec thẻ,
/// caption, có đổi trạng thái không — true thì router ghi lại store).
/// - `off` → gỡ (chỉ khi đang có huy hiệu; không có thì thẻ "không ai
///   mang").
/// - có target (mention hoặc UID số) → gắn cho người đó (ghi đè).
/// - không target + đang có người mang (còn hạn) → thẻ trạng thái.
/// - không target + không có ai → thẻ hướng dẫn.
pub fn giaadmin_handle(
    data: &mut ThreadData,
    target: Option<(&str, &str)>,
    args: &[String],
) -> (Value, String, bool) {
    let rest = args.join(" ").trim().to_string();
    if rest.eq_ignore_ascii_case("off") {
        return match data.fake_admin.take() {
            Some(st) => (
                giaadmin_card_spec(Some(&st), "off"),
                format!("{} đã mất huy hiệu Quản trị viên (GIẢ).", st.name),
                true,
            ),
            None => (
                giaadmin_card_spec(None, "none"),
                "Không ai đang mang huy hiệu giả.".to_string(),
                false,
            ),
        };
    }
    if let Some((uid, name)) = target {
        let st = fake_admin_set(data, uid, name);
        let caption = format!(
            "{} vừa nhận huy hiệu Quản trị viên (GIẢ) — hết hạn lúc {}.",
            st.name,
            fmt_hcm_time(st.until_ms)
        );
        return (giaadmin_card_spec(Some(&st), "set"), caption, true);
    }
    // Không target: dọn huy hiệu hết hạn (nếu có) rồi hiện trạng thái.
    let pruned = fake_admin_prune_expired(data);
    match &data.fake_admin {
        Some(st) => {
            let st = st.clone();
            (
                giaadmin_card_spec(Some(&st), "status"),
                format!(
                    "{} đang mang huy hiệu Quản trị viên (GIẢ) — hết hạn lúc {}.",
                    st.name,
                    fmt_hcm_time(st.until_ms)
                ),
                pruned,
            )
        }
        None => (giaadmin_card_spec(None, "usage"), String::new(), pruned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> ThreadData {
        ThreadData::default()
    }

    #[test]
    fn gan_huy_hieu_1_gio_va_con_han() {
        let mut d = data();
        let st = fake_admin_set(&mut d, "u1", "Quang");
        assert_eq!(st.until_ms - st.since_ms, GIAADMIN_DURATION_MS);
        assert_eq!(st.uid, "u1");
        assert_eq!(st.name, "Quang");
        assert!(fake_admin_active(&st));
        assert!(fake_admin_active_in(&d));
    }

    #[test]
    fn het_han_1_gio_thi_tu_mat() {
        let mut d = data();
        let mut st = fake_admin_set(&mut d, "u1", "Quang");
        // Giả lập đã qua 1 giờ: until nằm trong quá khứ.
        st.until_ms = now_ms() - 1000;
        d.fake_admin = Some(st.clone());
        assert!(!fake_admin_active(&st));
        assert!(!fake_admin_active_in(&d));
        assert!(fake_admin_prune_expired(&mut d));
        assert!(d.fake_admin.is_none());
        assert!(!fake_admin_prune_expired(&mut d));
    }

    #[test]
    fn gan_moi_ghi_de_nguoi_cu() {
        let mut d = data();
        fake_admin_set(&mut d, "u1", "A");
        let st = fake_admin_set(&mut d, "u2", "B");
        assert_eq!(st.uid, "u2");
        assert_eq!(d.fake_admin.as_ref().unwrap().uid, "u2");
    }

    #[test]
    fn go_huy_hieu_va_go_khi_khong_co_ai() {
        let mut d = data();
        assert!(!fake_admin_clear(&mut d));
        fake_admin_set(&mut d, "u1", "Quang");
        assert!(fake_admin_clear(&mut d));
        assert!(d.fake_admin.is_none());
    }

    #[test]
    fn the_ghi_ro_gia_khong_nham_admin_that() {
        let mut d = data();
        let st = fake_admin_set(&mut d, "u1", "Quang");
        let spec = giaadmin_card_spec(Some(&st), "set");
        assert_eq!(spec["type"], "media-card");
        assert_eq!(spec["emblem"], "👑");
        let title = spec["title"].as_str().unwrap();
        let subtitle = spec["subtitle"].as_str().unwrap();
        let source = spec["source"].as_str().unwrap();
        assert!(title.contains("Quản trị viên"));
        assert!(subtitle.contains("GIẢ"));
        assert!(subtitle.contains("KHÔNG phải admin thật"));
        assert!(source.contains("GIẢ ADMIN"));
        assert!(spec["footer"].as_str().unwrap().contains("Hết hạn lúc"));
        // Thẻ gỡ / hướng dẫn cũng phải ghi rõ GIẢ.
        let off = giaadmin_card_spec(Some(&st), "off");
        assert!(off["subtitle"].as_str().unwrap().contains("GIẢ"));
        let usage = giaadmin_card_spec(None, "usage");
        assert!(usage["title"].as_str().unwrap().contains("GIẢ"));
        assert!(usage["subtitle"]
            .as_str()
            .unwrap()
            .contains("KHÔNG dùng được lệnh admin thật"));
    }

    #[test]
    fn handle_off_set_status_usage() {
        let mut d = data();
        // Chưa ai mang + off → thẻ "không ai", không đổi trạng thái.
        let (spec, _, changed) = giaadmin_handle(&mut d, None, &["off".to_string()]);
        assert!(!changed);
        assert!(spec["title"].as_str().unwrap().contains("Không ai"));
        // Chưa ai mang + không args → thẻ hướng dẫn.
        let (spec, _, changed) = giaadmin_handle(&mut d, None, &[]);
        assert!(!changed);
        assert!(spec["title"].as_str().unwrap().contains("GIẢ"));
        // Gắn cho người được tag → đổi trạng thái, caption có tên + hạn.
        let (spec, caption, changed) =
            giaadmin_handle(&mut d, Some(("u9", "Lan")), &["@Lan".to_string()]);
        assert!(changed);
        assert!(caption.contains("Lan"));
        assert!(caption.contains("GIẢ"));
        assert_eq!(d.fake_admin.as_ref().unwrap().uid, "u9");
        // Không args nữa → thẻ trạng thái người đang mang.
        let (spec2, _, _) = giaadmin_handle(&mut d, None, &[]);
        assert_eq!(spec2["title"], spec["title"]);
        // off → gỡ, caption báo đã mất huy hiệu.
        let (_, caption, changed) = giaadmin_handle(&mut d, None, &["off".to_string()]);
        assert!(changed);
        assert!(caption.contains("Lan"));
        assert!(d.fake_admin.is_none());
    }
}
