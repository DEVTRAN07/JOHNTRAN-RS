//! Reaction đồng hồ đếm ngược game — port JS `COUNTDOWN_CLOCKS` +
//! `countdownReactionIcon` / `reactStartCountdown` / `scheduleStartCountdown`
//! (plugins/commands/tlmn.js + sam.js, bản JS gốc trước khi xóa ở c3e94d3).
//!
//! User chốt 2026-11-27 ~18:59 (cuộc gọi thoại): reaction đồng hồ KHÔNG
//! đứng yên — bot gửi 10 reaction đồng hồ, cứ mỗi 10s xóa 1 cái
//! (10 → 9 → 8...), đến hết 60s thì tự thu hồi tin nhắn.
//!
//! Giới hạn API Zalo (không phải lựa chọn thiết kế): một tài khoản chỉ có
//! ĐÚNG 1 reaction trên 1 tin nhắn — gửi reaction mới (icon khác) sẽ THAY
//! icon cũ, không cộng dồn. Vì vậy "gửi 10 cái, xóa 1 cái còn 9" được hiện
//! thực đúng như JS: MỘT reaction duy nhất trên tin đếm ngược, mỗi tick
//! đổi sang mặt đồng hồ tiếp theo (mặt cũ biến mất = "xóa 1 cái", mặt mới
//! hiện ra = "còn 9..."). Hết giờ thì thu hồi (undo) tin đó.
//!
//! Hai cửa sổ đếm ngược trong game, tick khác nhau theo đúng nguồn:
//! - Đếm ngược start 10s (commit 0adfff07, JS `START_COUNTDOWN_MS`):
//!   tick mỗi 1s như JS — 10 mặt 🕙..🕐 trong 10s, sau đó thu hồi tin start.
//! - Sảnh chờ Tiến Lên 60s (caption card "Bàn tự hủy sau 60 giây"):
//!   tick mỗi 10s đúng spec user — 🕙(0s) 🕘(10s) 🕗(20s) 🕖(30s) 🕕(40s)
//!   🕔(50s), hết 60s thu hồi card bàn (JS `recallRoomCards` khi hết sảnh).
//!   Sảnh chờ Sâm dài 5 phút dùng cùng khoảng tick 10s.

/// 11 mặt đồng hồ của JS, đúng thứ tự: 10h → 1h rồi ⏰ lúc hết giờ.
pub const COUNTDOWN_CLOCKS: [&str; 11] = [
    "🕙", "🕘", "🕗", "🕖", "🕕", "🕔", "🕓", "🕒", "🕑", "🕐", "⏰",
];

/// Khoảng tick đếm ngược start (ms) — như JS: mỗi 1s đổi 1 mặt trong 10s.
pub const CLOCK_START_TICK_MS: u64 = 1_000;
/// Khoảng tick sảnh chờ (ms) — đúng spec user: mỗi 10s xóa 1 mặt.
pub const CLOCK_LOBBY_TICK_MS: u64 = 10_000;
/// Số mặt đồng hồ tối đa trong 1 lần đếm ngược (10 mặt 🕙..🕐 + ⏰).
pub const CLOCK_MAX_TICKS: u64 = 10;

/// Mặt đồng hồ theo số giây còn lại — port y hệt JS `countdownReactionIcon`:
/// `index = clamp(10 - remaining, 0, 10)`. remaining=10 → 🕙, 1 → 🕐, 0 → ⏰.
pub fn countdown_reaction_icon(remaining_seconds: u64) -> &'static str {
    let index = 10usize.saturating_sub(remaining_seconds as usize).min(10);
    COUNTDOWN_CLOCKS[index]
}

/// Mặt đồng hồ cho tick đếm ngược start theo thời gian còn lại (ms):
/// còn 10s → 🕙 ... còn 1s → 🕐, hết giờ → ⏰ (làm tròn lên từng giây
/// như JS `Math.ceil((deadline - Date.now()) / 1000)`).
pub fn start_clock_face(remaining_ms: u64) -> &'static str {
    countdown_reaction_icon(remaining_ms.div_ceil(1000))
}

/// Mặt đồng hồ cho tick thứ `tick` của sảnh chờ (tick 0 lúc mở bàn):
/// tick 0 → 🕙, 1 → 🕘, ... — mỗi tick 10s đổi 1 mặt (10 → 9 → 8...).
/// Kẹp ở ⏰ khi hết mặt (sảnh Sâm dài 5 phút tick quá 10 lần).
pub fn lobby_clock_face(tick: usize) -> &'static str {
    COUNTDOWN_CLOCKS[tick.min(10)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_theo_giay_con_lai_nhu_js() {
        assert_eq!(countdown_reaction_icon(10), "🕙");
        assert_eq!(countdown_reaction_icon(9), "🕘");
        assert_eq!(countdown_reaction_icon(5), "🕔");
        assert_eq!(countdown_reaction_icon(1), "🕐");
        assert_eq!(countdown_reaction_icon(0), "⏰");
        // Kẹp trên: còn hơn 10s vẫn là mặt đầu.
        assert_eq!(countdown_reaction_icon(99), "🕙");
    }

    #[test]
    fn start_face_theo_ms_con_lai() {
        assert_eq!(start_clock_face(10_000), "🕙");
        assert_eq!(start_clock_face(9_001), "🕙");
        assert_eq!(start_clock_face(9_000), "🕘");
        assert_eq!(start_clock_face(1_000), "🕐");
        assert_eq!(start_clock_face(1), "🕐");
        assert_eq!(start_clock_face(0), "⏰");
    }

    #[test]
    fn lobby_face_theo_tick_10_giay() {
        assert_eq!(lobby_clock_face(0), "🕙");
        assert_eq!(lobby_clock_face(1), "🕘");
        assert_eq!(lobby_clock_face(2), "🕗");
        assert_eq!(lobby_clock_face(5), "🕔");
        // Kẹp ở ⏰ khi tick quá 10 lần (sảnh Sâm 5 phút).
        assert_eq!(lobby_clock_face(10), "⏰");
        assert_eq!(lobby_clock_face(99), "⏰");
    }

    #[test]
    fn muoi_mat_cho_10_giay_dem_nguoc() {
        // Đếm ngược start 10s: mỗi giây 1 mặt, đủ 10 mặt 🕙..🕐.
        let faces: Vec<&str> = (1..=10).rev().map(countdown_reaction_icon).collect();
        assert_eq!(
            faces,
            vec!["🕙", "🕘", "🕗", "🕖", "🕕", "🕔", "🕓", "🕒", "🕑", "🕐"]
        );
    }
}
