//! Tu Tiên — "Phi Thăng Tiên Giới" (lệnh `/tt`), GĐ1.
//!
//! Khung + dữ liệu theo nhóm, menu/cẩm nang, bật/tắt game, hồ sơ,
//! Linh Căn, đạo hiệu, điểm danh hằng ngày, chế độ gõ ngắn.
//!
//! # Hợp đồng nối dây cho router (theo mẫu `caro_cmd`)
//! - Logic thuần đồng bộ, không chạm Zalo API / store bất đồng bộ:
//!   `TuTienStore` (toàn cục, [`tutien_store()`]) giữ `TuTienState`
//!   trong RAM + bền qua restart nhờ file JSON `data/tutien.json`
//!   (ghi đồng bộ toàn bộ state mỗi lần đổi — cùng mẫu
//!   `MemTlmnWallet`/`data/tlmn_wallet.json`, vì handler đồng bộ
//!   không await được `store::JsonStore`).
//! - Router gọi [`TuTienStore::handle`] cho `/tt ...`, và
//!   [`is_tutien_short_message`] (đọc state đồng bộ, không await)
//!   cho tin nhắn thường không prefix, rồi gọi `handle` với args đã
//!   tách (xem [`parse_short_args`]).
//! - Mọi câu trả lời là [`TuTienReply::Card`] với spec JSON
//!   `type: "tutien"` (renderer ở `canvas::render::render_tutien`),
//!   hoặc [`TuTienReply::None`] khi im lặng (game TẮT, hoặc lệnh
//!   không làm gì — như JS `return false`).
//! - Tên game: user chốt 2026-11-30 "Phi Thăng Tiên Giới" (thay cho
//!   "Tiên Giới Phong Thần" trên banner gốc). Mọi tiêu đề/spec đều
//!   dùng tên mới; banner nhúng đã sửa plaque thành tên mới.
//!
//! # Những gì KHÔNG làm ở GĐ1
//! - BXH, luyen, pb/thap/sanboss/tm, cp/tui/mac/ban/soi, shop/choden/
//!   trade/pk, boss auto, đại chiến, reset (GĐ3–GĐ5). Trạng thái Boss
//!   tự động / Đại chiến trong menu GĐ1 luôn là TẮT (thật — chưa có
//!   tính năng), không hardcode BẬT.
//! - GĐ2 đã thêm: va/van/tinhtoa/dk + công thức EXP/lực chiến dùng
//!   chung + chốt cảnh giới (cấp hiệu dụng kẹt tầng 9 tới khi độ kiếp
//!   thành công) + gõ ngắn 4 từ khóa mới. Xem `level_and_exp_capped`.
//! - Layout thẻ Canvas cuối cùng: GĐ1 dùng renderer tạm đơn giản
//!   (nền Aurora + tiêu đề + hàng/l dòng từ spec); 2 worker thiết
//!   kế đang render mẫu tất cả loại thẻ bằng renderer thật để user
//!   chốt, coordinator sẽ gửi layout đã duyệt để ráp vào sau.
//!   Spec JSON (`tutien_canvas_spec`) đã tách riêng để chỉ cần đổi
//!   renderer, không đổi logic/spec.

use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// Tên lệnh.
pub const TUTIEN_NAME: &str = "tt";
/// Mô tả (registry).
pub const TUTIEN_DESCRIPTION: &str = "Phi Thăng Tiên Giới — tu tiên theo nhóm";
/// Cách dùng (registry).
pub const TUTIEN_USAGE: &str = "tt [hd|hoso|linhcan|daohieu|diemdanh|va|van|tinhtoa|dk|on|off|join|out]";

/// File lưu bền state Tu Tiên (cùng thư mục `data/` với
/// `data/tlmn_wallet.json`; `.gitignore` đã chặn `data/*`).
pub const TUTIEN_FILE: &str = "data/tutien.json";
/// Biến môi trường đổi đường dẫn file (vd test / chạy nhiều bot).
pub const TUTIEN_FILE_ENV: &str = "TUTIEN_FILE";

/// Từ khóa subcommand GĐ1+GĐ2 nhận ở chế độ gõ ngắn (không prefix).
pub const SHORT_KEYWORDS: &[&str] = &[
    "hd", "hoso", "linhcan", "daohieu", "diemdanh", "on", "off", "va", "van", "tinhtoa", "dk",
];

// ── Linh Căn Ngũ Hành ───────────────────────────────────────────────────────

/// Linh Căn Ngũ Hành — random khi tạo hồ sơ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LinhCan {
    Kim,
    Moc,
    Thuy,
    Hoa,
    Tho,
}

impl Default for LinhCan {
    fn default() -> Self {
        LinhCan::Kim
    }
}

impl LinhCan {
    /// Random 1 trong 5 hành (đều nhau).
    pub fn random() -> Self {
        match rand::thread_rng().gen_range(0..5) {
            0 => LinhCan::Kim,
            1 => LinhCan::Moc,
            2 => LinhCan::Thuy,
            3 => LinhCan::Hoa,
            _ => LinhCan::Tho,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LinhCan::Kim => "Kim",
            LinhCan::Moc => "Mộc",
            LinhCan::Thuy => "Thủy",
            LinhCan::Hoa => "Hỏa",
            LinhCan::Tho => "Thổ",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            LinhCan::Kim => "⚔️",
            LinhCan::Moc => "🌿",
            LinhCan::Thuy => "💧",
            LinhCan::Hoa => "🔥",
            LinhCan::Tho => "🪨",
        }
    }

    /// Hành được hành này sinh ra (tương sinh).
    pub fn sinh(self) -> LinhCan {
        match self {
            LinhCan::Kim => LinhCan::Thuy,
            LinhCan::Moc => LinhCan::Hoa,
            LinhCan::Thuy => LinhCan::Moc,
            LinhCan::Hoa => LinhCan::Tho,
            LinhCan::Tho => LinhCan::Kim,
        }
    }

    /// Hành bị hành này khắc (tương khắc).
    pub fn khac(self) -> LinhCan {
        match self {
            LinhCan::Kim => LinhCan::Moc,
            LinhCan::Moc => LinhCan::Tho,
            LinhCan::Thuy => LinhCan::Hoa,
            LinhCan::Hoa => LinhCan::Kim,
            LinhCan::Tho => LinhCan::Thuy,
        }
    }

    /// Đạo hiệu mặc định theo Linh Căn (≤ 12 ký tự).
    pub fn default_dao_hieu(self) -> &'static str {
        match self {
            LinhCan::Kim => "Kim Kiếm Tiên",
            LinhCan::Moc => "Thanh Mộc Tiên",
            LinhCan::Thuy => "Huyền Thủy Tiên",
            LinhCan::Hoa => "Liệt Hỏa Tiên",
            LinhCan::Tho => "Hậu Thổ Tiên",
        }
    }

    /// Mô tả ngắn về hành.
    pub fn desc(self) -> &'static str {
        match self {
            LinhCan::Kim => "Cương mãnh, sắc bén — công kích mạnh.",
            LinhCan::Moc => "Sinh sôi, bền bỉ — hồi phục tốt.",
            LinhCan::Thuy => "Mềm dẻo, linh hoạt — biến hóa khôn lường.",
            LinhCan::Hoa => "Bùng nổ, dữ dội — sát thương lớn.",
            LinhCan::Tho => "Vững chãi, trầm ổn — phòng thủ kiên cố.",
        }
    }
}

// ── Cảnh giới / level / EXP ────────────────────────────────────────────────

/// EXP cần để lên từ `level` → `level + 1`.
pub fn exp_to_next(level: u32) -> u64 {
    100u64.saturating_mul(level.max(1) as u64)
}

/// Tính (level, exp trong cấp hiện tại) từ tổng EXP.
pub fn level_from_exp(mut exp: u64) -> (u32, u64) {
    let mut level = 1u32;
    loop {
        let need = exp_to_next(level);
        if exp < need {
            return (level, exp);
        }
        exp -= need;
        level = level.saturating_add(1);
    }
}

/// (Tên cảnh giới, tầng trong cảnh giới) theo level:
/// Luyện Khí (1–9) → Trúc Cơ (10–19) → Kim Đan (20–29) →
/// Nguyên Anh (30–39) → Hóa Thần (40–49) → Luyện Hư (50–59) →
/// Đại Thừa (60+).
pub fn realm_parts(level: u32) -> (&'static str, u32) {
    match level {
        1..=9 => ("Luyện Khí", level),
        10..=19 => ("Trúc Cơ", level - 9),
        20..=29 => ("Kim Đan", level - 19),
        30..=39 => ("Nguyên Anh", level - 29),
        40..=49 => ("Hóa Thần", level - 39),
        50..=59 => ("Luyện Hư", level - 49),
        _ => ("Đại Thừa", level - 59),
    }
}

/// Tên cảnh giới theo level, vd "Luyện Khí tầng 7".
pub fn realm_name(level: u32) -> String {
    let (realm, tier) = realm_parts(level);
    format!("{realm} tầng {tier}")
}

/// Lực chiến: 100 + 50/cấp + 5/chuỗi điểm danh.
pub fn power_of(level: u32, streak: u32) -> i64 {
    100 + (level.saturating_sub(1) as i64) * 50 + (streak as i64) * 5
}

// ── GĐ2: công thức EXP / lực chiến dùng chung (GĐ3–GĐ5 dùng tiếp) ──────────
//
// Mọi công thức tập trung ở đây để các giai đoạn sau dùng chung 1 nguồn
// thật, không mỗi lệnh tự tính 1 kiểu:
// - EXP/cấp: `exp_to_next(level) = 100 × level` (GĐ1, giữ nguyên).
// - Cảnh giới: 10 cấp/cảnh giới (GĐ1); lên cảnh giới PHẢI độ kiếp —
//   EXP vượt ngưỡng vẫn tích lũy nhưng cấp hiệu dụng kẹt ở tầng 9 của
//   cảnh giới hiện tại cho tới khi `/tt dk` thành công (xem
//   `level_and_exp_capped` / `needs_breakthrough`).
// - Lực chiến: `power_of` (cấp + chuỗi) + 20/ải đã qua.
// - Vượt ải: độ khó ải tăng theo số ải; tỉ lệ thắng theo chênh lực chiến.
// - Tĩnh tọa: EXP theo giờ trôi, có cap + cooldown.
// - Độ kiếp: tỉ lệ theo tầng trong cảnh giới + lực chiến.

/// Tổng EXP cần để đạt `level` (từ cấp 1): Σ 100×l (l = 1..level-1)
/// = 50 × level × (level − 1).
pub fn total_exp_to_level(level: u32) -> u64 {
    let l = level.max(1) as u64;
    50 * l * (l - 1)
}

/// Cấp tối đa khi đã mở `realms_unlocked` cảnh giới: 1 → tầng 9
/// (Luyện Khí), 2 → 19 (Trúc Cơ), ... Giá trị 0 (hồ sơ cũ thiếu
/// field) được coi như 1 — chưa mở thêm cảnh giới nào.
pub fn breakthrough_cap(realms_unlocked: u32) -> u32 {
    realms_unlocked.max(1) * 10 - 1
}

/// (Cấp hiệu dụng, EXP trong cấp) từ tổng EXP + số cảnh giới đã mở.
/// Vượt ngưỡng cảnh giới mà chưa độ kiếp → kẹt ở tầng 9, EXP dư
/// vẫn tích lũy (hiện đầy thanh EXP) chờ `/tt dk`.
pub fn level_and_exp_capped(exp: u64, realms_unlocked: u32) -> (u32, u64) {
    let (natural, in_level) = level_from_exp(exp);
    let cap = breakthrough_cap(realms_unlocked);
    if natural <= cap {
        (natural, in_level)
    } else {
        (cap, exp.saturating_sub(total_exp_to_level(cap)))
    }
}

/// true khi tổng EXP đã đủ lên cấp vượt ngưỡng cảnh giới (cần độ kiếp).
pub fn needs_breakthrough(exp: u64, realms_unlocked: u32) -> bool {
    level_from_exp(exp).0 > breakthrough_cap(realms_unlocked)
}

/// EXP còn thiếu để chạm ngưỡng độ kiếp (0 khi đã chạm).
pub fn exp_to_breakthrough(exp: u64, realms_unlocked: u32) -> u64 {
    let cap = breakthrough_cap(realms_unlocked);
    total_exp_to_level(cap + 1).saturating_sub(exp)
}

/// Lực chiến đầy đủ: `power_of` (cấp + chuỗi điểm danh) + 20/ải đã qua
/// (ải 1 chưa cộng — `stage` là ải HIỆN TẠI, đã qua `stage − 1` ải).
pub fn power_of_full(level: u32, streak: u32, stage: u32) -> i64 {
    power_of(level, streak) + (stage.max(1).saturating_sub(1) as i64) * 20
}

/// Độ khó ải N (lực chiến quái): 70 + 45/ải (ải 1 = 70).
pub fn stage_difficulty(stage: u32) -> i64 {
    70 + (stage.max(1).saturating_sub(1) as i64) * 45
}

/// Tỉ lệ thắng vượt ải: 50% khi ngang lực chiến, ±1% mỗi 6 lực chiến
/// chênh, kẹp [5%, 95%] — không bao giờ chắc thắng/chắc thua.
pub fn va_win_chance(power: i64, stage: u32) -> f64 {
    let diff = power - stage_difficulty(stage);
    (0.5 + diff as f64 / 600.0).clamp(0.05, 0.95)
}

/// Thưởng thắng ải N: EXP 50 + 15N, Linh Thạch 30 + 10N.
pub fn va_reward(stage: u32) -> (u64, i64) {
    let n = stage.max(1) as u64;
    (50 + n * 15, 30 + n as i64 * 10)
}

/// Thưởng quét nhanh: 70% thưởng vượt ải (làm tròn xuống).
pub fn van_reward(stage: u32) -> (u64, i64) {
    let (exp, lt) = va_reward(stage);
    (exp * 70 / 100, lt * 70 / 100)
}

/// EXP/giờ tĩnh tọa: 50 + 10/cấp hiệu dụng.
pub fn meditation_rate_per_hour(level: u32) -> u64 {
    50 + level.max(1) as u64 * 10
}

/// Tỉ lệ độ kiếp thành công: 45% + 2%/tầng trong cảnh giới
/// (tầng 9 → +18%) + lực chiến/10000 (tối đa +15%) + 2% Linh Căn
/// hộ thể, kẹp [30%, 90%].
pub fn dk_success_chance(level: u32, power: i64) -> f64 {
    let (_, tier) = realm_parts(level.max(1));
    let chance = 0.45 + tier as f64 * 0.02 + (power.max(0).min(1500) as f64) / 10_000.0 + 0.02;
    chance.clamp(0.30, 0.90)
}

/// Cooldown thua vượt ải: 5 phút mới đánh lại được.
pub const VA_LOSE_COOLDOWN_MS: u64 = 5 * 60 * 1_000;
/// Cooldown quét nhanh: 30 phút/lần (riêng với cooldown thua của va).
pub const VAN_COOLDOWN_MS: u64 = 30 * 60 * 1_000;
/// Tĩnh tọa: nhận EXP tối thiểu sau 1 giờ, tối đa tính 8 giờ/lần.
pub const MEDITATION_COOLDOWN_MS: u64 = 60 * 60 * 1_000;
pub const MEDITATION_MAX_HOURS: u32 = 8;
/// Cooldown sau khi độ kiếp thất bại: 5 phút.
pub const DK_FAIL_COOLDOWN_MS: u64 = 5 * 60 * 1_000;
/// EXP an ủi khi vượt ải / quét nhanh thua.
pub const VA_CONSOLATION_EXP: u64 = 5;
/// Độ kiếp thất bại: mất 15% EXP dư trên ngưỡng + 10% Linh Thạch.
pub const DK_FAIL_EXP_LOSS_PCT: u64 = 15;
pub const DK_FAIL_LT_LOSS_PCT: u64 = 10;

/// Tên vùng theo số ải (xoay vòng 10 vùng).
pub fn stage_zone_name(stage: u32) -> &'static str {
    const ZONES: [&str; 10] = [
        "Rừng U Minh",
        "Động Hắc Phong",
        "Hồ Băng Tâm",
        "Núi Lôi Kiếp",
        "Sa Mạc Liệt Hỏa",
        "Đầm Độc Vụ",
        "Cốc Vạn Kiếm",
        "Tháp Trấn Yêu",
        "Biển Huyết Ma",
        "Đỉnh Thiên Môn",
    ];
    ZONES[((stage.max(1) - 1) % 10) as usize]
}

/// Tên quái thủ theo số ải (xoay vòng 10 quái).
pub fn stage_monster_name(stage: u32) -> &'static str {
    const MONSTERS: [&str; 10] = [
        "U Minh Lang Vương",
        "Hắc Phong Quỷ Vương",
        "Băng Tâm Thủy Quái",
        "Lôi Kiếp Thiên Thú",
        "Liệt Hỏa Ma Quân",
        "Độc Vụ Yêu Vương",
        "Vạn Kiếm Lão Tổ",
        "Trấn Yêu Ma Tướng",
        "Huyết Ma Lão Quái",
        "Thiên Môn Thủ Vệ",
    ];
    MONSTERS[((stage.max(1) - 1) % 10) as usize]
}

// ── Ngày Asia/Saigon (UTC+7) ───────────────────────────────────────────────

/// Ngày hiện tại dạng "YYYY-MM-DD" (múi giờ +07 như JS).
pub fn saigon_date(now_ms: u64) -> String {
    let (y, m, d) = civil_from_days((now_ms / 1_000 + 7 * 3_600) / 86_400);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Ngày hôm qua dạng "YYYY-MM-DD" (múi giờ +07).
pub fn saigon_yesterday(now_ms: u64) -> String {
    let days = ((now_ms / 1_000 + 7 * 3_600) / 86_400).saturating_sub(1);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Thuật toán civil-from-days (Howard Hinnant) — cùng mẫu
/// `current_month_key` của Caro.
fn civil_from_days(z: u64) -> (i64, u32, u32) {
    let z = z as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

// ── Model người chơi / state ───────────────────────────────────────────────

/// Hồ sơ 1 người chơi trong 1 nhóm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    pub uid: String,
    pub name: String,
    pub linh_can: LinhCan,
    pub dao_hieu: String,
    /// Linh Thạch (tiền trong game).
    pub linh_thach: i64,
    /// Tổng EXP (level suy ra từ đây).
    pub exp: u64,
    /// Số ngày điểm danh liên tiếp.
    pub streak: u32,
    /// Ngày điểm danh cuối ("YYYY-MM-DD", Asia/Saigon).
    pub last_checkin: String,
    /// Các ngày điểm danh gần đây ("YYYY-MM-DD", tối đa 14 ngày —
    /// thẻ điểm danh vẽ tuần hiện tại từ đây).
    #[serde(default)]
    pub recent_checkins: Vec<String>,
    /// Chế độ gõ lệnh ngắn (tt join).
    pub short_mode: bool,
    /// Ải hiện tại (vượt ải GĐ2). 0 = chưa từng đánh → coi như ải 1.
    pub stage: u32,
    /// Mốc ms (epoch) hết cooldown thua vượt ải (0 = không bị chặn).
    pub va_blocked_until_ms: u64,
    /// Mốc ms hết cooldown quét nhanh (riêng với cooldown thua của va).
    pub van_blocked_until_ms: u64,
    /// Mốc ms lần tĩnh tọa nhận EXP gần nhất (0 = chưa từng tĩnh tọa).
    pub last_meditation_ms: u64,
    /// Mốc ms hết cooldown sau khi độ kiếp thất bại.
    pub dk_blocked_until_ms: u64,
    /// Số cảnh giới đã mở bằng độ kiếp (0 = hồ sơ cũ → coi như 1,
    /// chỉ Luyện Khí; độ kiếp thành công +1).
    pub realms_unlocked: u32,
}

impl Default for Player {
    fn default() -> Self {
        Player {
            uid: String::new(),
            name: String::new(),
            linh_can: LinhCan::Kim,
            dao_hieu: String::new(),
            linh_thach: 0,
            exp: 0,
            streak: 0,
            last_checkin: String::new(),
            recent_checkins: Vec::new(),
            short_mode: false,
            stage: 1,
            va_blocked_until_ms: 0,
            van_blocked_until_ms: 0,
            last_meditation_ms: 0,
            dk_blocked_until_ms: 0,
            realms_unlocked: 1,
        }
    }
}

impl Player {
    /// Cấp HIỆU DỤNG — kẹt ở tầng 9 cảnh giới hiện tại khi EXP đã
    /// vượt ngưỡng mà chưa độ kiếp (GĐ2).
    pub fn level(&self) -> u32 {
        level_and_exp_capped(self.exp, self.realms_unlocked).0
    }
    /// Cấp suy ra thẳng từ tổng EXP, bỏ qua chốt cảnh giới (độ kiếp
    /// dùng để biết người chơi đã chạm ngưỡng chưa).
    pub fn natural_level(&self) -> u32 {
        level_from_exp(self.exp).0
    }
    pub fn exp_in_level(&self) -> u64 {
        level_and_exp_capped(self.exp, self.realms_unlocked).1
    }
    pub fn realm(&self) -> String {
        realm_name(self.level())
    }
    /// Lực chiến đầy đủ (cấp hiệu dụng + chuỗi + ải đã qua).
    pub fn power(&self) -> i64 {
        power_of_full(self.level(), self.streak, self.stage_no())
    }
    /// Ải hiện tại (hồ sơ cũ stage = 0 → ải 1).
    pub fn stage_no(&self) -> u32 {
        self.stage.max(1)
    }
    /// true khi EXP đã đủ lên cấp vượt ngưỡng cảnh giới (cần `/tt dk`).
    pub fn needs_breakthrough(&self) -> bool {
        needs_breakthrough(self.exp, self.realms_unlocked)
    }
    /// EXP còn thiếu để chạm ngưỡng độ kiếp (0 khi đã chạm).
    pub fn exp_to_breakthrough(&self) -> u64 {
        exp_to_breakthrough(self.exp, self.realms_unlocked)
    }
}

/// Toàn bộ state Tu Tiên: key hồ sơ `"group_id:uid"`, cờ bật/tắt
/// theo nhóm (vắng = TẮT — nhóm mới mặc định TẮT như bot OFF).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TuTienState {
    pub players: HashMap<String, Player>,
    pub groups_enabled: HashMap<String, bool>,
}

fn player_key(thread_id: &str, uid: &str) -> String {
    format!("{thread_id}:{uid}")
}

impl TuTienState {
    pub fn is_enabled(&self, thread_id: &str) -> bool {
        self.groups_enabled.get(thread_id).copied().unwrap_or(false)
    }

    pub fn set_enabled(&mut self, thread_id: &str, enabled: bool) {
        self.groups_enabled.insert(thread_id.to_string(), enabled);
    }

    pub fn get(&self, thread_id: &str, uid: &str) -> Option<&Player> {
        self.players.get(&player_key(thread_id, uid))
    }

    /// Lấy hồ sơ, chưa có thì tạo mới (random Linh Căn + đạo hiệu
    /// mặc định theo Linh Căn, Linh Thạch 0, Luyện Khí tầng 1).
    pub fn get_or_create(&mut self, thread_id: &str, uid: &str, name: &str) -> &mut Player {
        let key = player_key(thread_id, uid);
        self.players.entry(key).or_insert_with(|| {
            let linh_can = LinhCan::random();
            Player {
                uid: uid.to_string(),
                name: crate::clean_name(name, "Đạo hữu"),
                linh_can,
                dao_hieu: linh_can.default_dao_hieu().to_string(),
                linh_thach: 0,
                exp: 0,
                streak: 0,
                last_checkin: String::new(),
                recent_checkins: Vec::new(),
                short_mode: false,
                stage: 1,
                va_blocked_until_ms: 0,
                van_blocked_until_ms: 0,
                last_meditation_ms: 0,
                dk_blocked_until_ms: 0,
                realms_unlocked: 1,
            }
        })
    }

    pub fn short_mode(&self, thread_id: &str, uid: &str) -> bool {
        self.get(thread_id, uid).is_some_and(|p| p.short_mode)
    }

    pub fn set_short_mode(&mut self, thread_id: &str, uid: &str, name: &str, on: bool) {
        self.get_or_create(thread_id, uid, name).short_mode = on;
    }
}

impl TuTienState {
    /// Số đạo hữu đã có hồ sơ trong nhóm (hiện trên thẻ menu).
    pub fn player_count(&self, thread_id: &str) -> usize {
        let prefix = format!("{thread_id}:");
        self.players.keys().filter(|k| k.starts_with(&prefix)).count()
    }
}

/// Tuần điểm danh hiện tại (thứ 2 → Chủ nhật, Asia/Saigon): true =
/// ngày đó đã điểm danh. Tính từ `recent_checkins` của người chơi.
pub fn week_checkins(p: &Player, now_ms: u64) -> [bool; 7] {
    let days = (now_ms / 1_000 + 7 * 3_600) / 86_400;
    // 1970-01-01 là thứ 5 → thứ trong tuần tính từ Chủ nhật = (days+4)%7.
    let weekday_sun0 = (days + 4) % 7;
    let monday = days.saturating_sub((weekday_sun0 + 6) % 7);
    let mut week = [false; 7];
    for i in 0..7u64 {
        let (y, m, d) = civil_from_days(monday + i);
        let ds = format!("{y:04}-{m:02}-{d:02}");
        week[i as usize] = p.recent_checkins.iter().any(|x| x == &ds);
    }
    week
}

/// Tỉ lệ Linh Căn trong nhóm (thứ tự Kim, Mộc, Thủy, Hỏa, Thổ) —
/// số thật đếm từ hồ sơ nhóm, làm tròn phần trăm (tổng ≈ 100).
pub fn linhcan_distribution(state: &TuTienState, thread_id: &str) -> [(LinhCan, u32); 5] {
    let order = [LinhCan::Kim, LinhCan::Moc, LinhCan::Thuy, LinhCan::Hoa, LinhCan::Tho];
    let prefix = format!("{thread_id}:");
    let mut counts = [0u32; 5];
    let mut total = 0u32;
    for (k, p) in &state.players {
        if k.starts_with(&prefix) {
            total += 1;
            if let Some(idx) = order.iter().position(|e| *e == p.linh_can) {
                counts[idx] += 1;
            }
        }
    }
    let mut out = [(LinhCan::Kim, 0u32); 5];
    for (i, lc) in order.iter().enumerate() {
        let pct = if total == 0 { 0 } else { (100 * counts[i] + total / 2) / total };
        out[i] = (*lc, pct);
    }
    out
}

/// Kết quả điểm danh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckinOutcome {
    /// true khi hôm nay đã điểm danh rồi (lần 2 bị chặn).
    pub already: bool,
    /// Linh Thạch nhận được lần này (0 khi đã điểm danh).
    pub reward: i64,
    /// Chuỗi điểm danh sau lần này.
    pub streak: u32,
    /// true khi lên cấp nhờ EXP điểm danh.
    pub leveled_up: bool,
    pub new_level: u32,
}

/// Điểm danh hằng ngày: 1 lần/ngày/người/nhóm theo ngày Asia/Saigon.
/// Thưởng 100 + 10×(chuỗi−1, tối đa +100) Linh Thạch, +10 EXP.
pub fn checkin(state: &mut TuTienState, thread_id: &str, uid: &str, name: &str, now_ms: u64) -> CheckinOutcome {
    let today = saigon_date(now_ms);
    let yesterday = saigon_yesterday(now_ms);
    let p = state.get_or_create(thread_id, uid, name);
    if p.last_checkin == today {
        return CheckinOutcome {
            already: true,
            reward: 0,
            streak: p.streak,
            leveled_up: false,
            new_level: p.level(),
        };
    }
    let old_level = p.level();
    p.streak = if p.last_checkin == yesterday { p.streak + 1 } else { 1 };
    let bonus = ((p.streak.saturating_sub(1)) as i64 * 10).min(100);
    let reward = 100 + bonus;
    p.linh_thach += reward;
    p.exp += 10;
    p.last_checkin = today.clone();
    if !p.recent_checkins.contains(&today) {
        p.recent_checkins.push(today);
    }
    if p.recent_checkins.len() > 14 {
        let cut = p.recent_checkins.len() - 14;
        p.recent_checkins.drain(..cut);
    }
    let new_level = p.level();
    CheckinOutcome {
        already: false,
        reward,
        streak: p.streak,
        leveled_up: new_level > old_level,
        new_level,
    }
}

/// Đặt đạo hiệu mới: tối đa 12 ký tự, chỉ chữ/số/khoảng trắng.
/// Trả Err(reason) khi không hợp lệ (lý do hiện lên thẻ).
/// Hồ sơ được tạo trước khi validate — lần đổi lỗi vẫn để lại hồ sơ
/// mặc định (như /tt daohieu không args), chỉ không đổi tên.
pub fn set_dao_hieu(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    raw: &str,
) -> Result<String, &'static str> {
    let cleaned: String = raw.trim().split_whitespace().collect::<Vec<_>>().join(" ");
    let p = state.get_or_create(thread_id, uid, name);
    if cleaned.is_empty() {
        return Err("empty");
    }
    if cleaned.chars().count() > 12 {
        return Err("too_long");
    }
    if !cleaned
        .chars()
        .all(|c| c.is_alphanumeric() || c == ' ')
    {
        return Err("bad_chars");
    }
    p.dao_hieu = cleaned.clone();
    Ok(cleaned)
}

// ── GĐ2: vượt ải / quét nhanh / tĩnh tọa / độ kiếp ────────────────────────
//
// `roll` (0.0..1.0) được truyền vào từ ngoài để test quyết định được:
// thắng khi `roll < tỉ lệ`. Handler thật truyền `rand` roll.

/// Kết quả 1 lần đánh/quét ải.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageFight {
    pub win: bool,
    pub stage_fought: u32,
    pub new_stage: u32,
    pub chance: f64,
    pub exp: u64,
    pub lt: i64,
    pub rounds: u32,
    pub leveled_up: bool,
    pub new_level: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StageResult {
    Fought(StageFight),
    Cooldown { remaining_ms: u64 },
}

fn stage_rounds(roll: f64) -> u32 {
    3 + (roll.clamp(0.0, 0.999) * 4.0) as u32
}

/// Vượt ải: đánh ải hiện tại. Thắng → lên ải, +EXP + Linh Thạch.
/// Thua → +5 EXP an ủi, cooldown 5 phút. Đang cooldown thua → chặn.
pub fn va_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> StageResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.va_blocked_until_ms {
        return StageResult::Cooldown { remaining_ms: p.va_blocked_until_ms - now_ms };
    }
    let stage = p.stage_no();
    let power = p.power();
    let chance = va_win_chance(power, stage);
    let win = roll < chance;
    let rounds = stage_rounds(roll);
    let old_level = p.level();
    if win {
        let (exp, lt) = va_reward(stage);
        p.exp += exp;
        p.linh_thach += lt;
        p.stage = stage + 1;
        let new_level = p.level();
        StageResult::Fought(StageFight {
            win: true,
            stage_fought: stage,
            new_stage: stage + 1,
            chance,
            exp,
            lt,
            rounds,
            leveled_up: new_level > old_level,
            new_level,
        })
    } else {
        p.exp += VA_CONSOLATION_EXP;
        p.va_blocked_until_ms = now_ms + VA_LOSE_COOLDOWN_MS;
        let new_level = p.level();
        StageResult::Fought(StageFight {
            win: false,
            stage_fought: stage,
            new_stage: stage,
            chance,
            exp: VA_CONSOLATION_EXP,
            lt: 0,
            rounds,
            leveled_up: new_level > old_level,
            new_level,
        })
    }
}

/// Quét nhanh ải hiện tại bằng lực chiến (không đánh trận chi tiết):
/// thưởng 70% vượt ải, cooldown riêng 30 phút/lần (kể cả thắng lẫn
/// thua — khác cooldown thua 5 phút của `/tt va`). Không gửi WebP/
/// sticker động — chỉ trả thẻ kết quả (xem spec kind `"van"`).
pub fn van_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> StageResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.van_blocked_until_ms {
        return StageResult::Cooldown { remaining_ms: p.van_blocked_until_ms - now_ms };
    }
    let stage = p.stage_no();
    let power = p.power();
    let chance = va_win_chance(power, stage);
    let win = roll < chance;
    let rounds = 1;
    let old_level = p.level();
    // Quét nhanh luôn tốn lượt (cooldown 30 phút) dù thắng hay thua.
    p.van_blocked_until_ms = now_ms + VAN_COOLDOWN_MS;
    if win {
        let (exp, lt) = van_reward(stage);
        p.exp += exp;
        p.linh_thach += lt;
        p.stage = stage + 1;
        let new_level = p.level();
        StageResult::Fought(StageFight {
            win: true,
            stage_fought: stage,
            new_stage: stage + 1,
            chance,
            exp,
            lt,
            rounds,
            leveled_up: new_level > old_level,
            new_level,
        })
    } else {
        p.exp += VA_CONSOLATION_EXP;
        let new_level = p.level();
        StageResult::Fought(StageFight {
            win: false,
            stage_fought: stage,
            new_stage: stage,
            chance,
            exp: VA_CONSOLATION_EXP,
            lt: 0,
            rounds,
            leveled_up: new_level > old_level,
            new_level,
        })
    }
}

/// Kết quả 1 lần tĩnh tọa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeditationResult {
    Claimed { hours: u32, exp: u64, rate: u64, leveled_up: bool, new_level: u32 },
    Cooldown { remaining_ms: u64 },
}

/// Tĩnh tọa: nhận EXP theo thời gian trôi từ lần tĩnh tọa trước.
/// Lần đầu tính 1 giờ. Chưa đủ 1 giờ → cooldown. Tối đa tính 8 giờ/lần.
pub fn meditation_claim(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
) -> MeditationResult {
    let p = state.get_or_create(thread_id, uid, name);
    let rate = meditation_rate_per_hour(p.level());
    let old_level = p.level();
    if p.last_meditation_ms == 0 {
        p.exp += rate;
        p.last_meditation_ms = now_ms;
        let new_level = p.level();
        return MeditationResult::Claimed {
            hours: 1,
            exp: rate,
            rate,
            leveled_up: new_level > old_level,
            new_level,
        };
    }
    let elapsed = now_ms.saturating_sub(p.last_meditation_ms);
    if elapsed < MEDITATION_COOLDOWN_MS {
        return MeditationResult::Cooldown { remaining_ms: MEDITATION_COOLDOWN_MS - elapsed };
    }
    let hours = ((elapsed / MEDITATION_COOLDOWN_MS) as u32).min(MEDITATION_MAX_HOURS).max(1);
    let exp = rate * hours as u64;
    p.exp += exp;
    p.last_meditation_ms = now_ms;
    let new_level = p.level();
    MeditationResult::Claimed { hours, exp, rate, leveled_up: new_level > old_level, new_level }
}

/// Kết quả 1 lần độ kiếp.
#[derive(Debug, Clone, PartialEq)]
pub enum DkResult {
    Success { old_realm: String, new_realm: String, chance: f64, strikes: u32, new_level: u32 },
    Fail { old_realm: String, chance: f64, strikes: u32, lost_exp: u64, lost_lt: i64 },
    NotReady { need_exp: u64 },
    Cooldown { remaining_ms: u64 },
}

/// Độ kiếp: chỉ khi EXP đã chạm ngưỡng lên cảnh giới (cấp hiệu dụng
/// kẹt tầng 9). Thành công → mở cảnh giới mới (+1 `realms_unlocked`),
/// cấp nhảy lên theo EXP thật. Thất bại → mất 15% EXP dư trên ngưỡng
/// + 10% Linh Thạch, cooldown 5 phút.
pub fn dk_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> DkResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.dk_blocked_until_ms {
        return DkResult::Cooldown { remaining_ms: p.dk_blocked_until_ms - now_ms };
    }
    if !p.needs_breakthrough() {
        return DkResult::NotReady { need_exp: p.exp_to_breakthrough() };
    }
    let old_realm = p.realm();
    let chance = dk_success_chance(p.level(), p.power());
    if roll < chance {
        p.realms_unlocked = p.realms_unlocked.max(1) + 1;
        let new_realm = p.realm();
        let new_level = p.level();
        DkResult::Success { old_realm, new_realm, chance, strikes: 9, new_level }
    } else {
        let cap = breakthrough_cap(p.realms_unlocked);
        let surplus = p.exp.saturating_sub(total_exp_to_level(cap));
        let lost_exp = surplus * DK_FAIL_EXP_LOSS_PCT / 100;
        let lost_lt = p.linh_thach.max(0) * DK_FAIL_LT_LOSS_PCT as i64 / 100;
        p.exp = p.exp.saturating_sub(lost_exp);
        p.linh_thach -= lost_lt;
        p.dk_blocked_until_ms = now_ms + DK_FAIL_COOLDOWN_MS;
        let strikes = 3 + (roll.clamp(0.0, 0.999) * 6.0) as u32;
        DkResult::Fail { old_realm, chance, strikes, lost_exp, lost_lt }
    }
}

// ── Store bền qua restart (file JSON, mẫu MemTlmnWallet) ───────────────────

/// Store Tu Tiên: RAM + file JSON `data/tutien.json`.
#[derive(Debug, Default)]
pub struct TuTienStore {
    state: TuTienState,
    file: Option<PathBuf>,
}

impl TuTienStore {
    /// Chỉ RAM (test dùng).
    pub fn new() -> Self {
        Self::default()
    }

    /// Bền qua restart: nạp state từ file JSON nếu có.
    pub fn with_file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let state = load_state_file(&path);
        Self { state, file: Some(path) }
    }

    /// Bền với đường dẫn từ `TUTIEN_FILE` (mặc định `data/tutien.json`).
    pub fn persisted() -> Self {
        let path = std::env::var(TUTIEN_FILE_ENV).unwrap_or_else(|_| TUTIEN_FILE.to_string());
        Self::with_file(path)
    }

    pub fn state(&self) -> &TuTienState {
        &self.state
    }

    /// Ghi toàn bộ state ra file JSON. `file = None` (chỉ RAM) → true.
    fn persist(&self) -> bool {
        let Some(path) = &self.file else {
            return true;
        };
        let Ok(json) = serde_json::to_string(&self.state) else {
            return false;
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        std::fs::write(path, json).is_ok()
    }

    /// Xử lý 1 lệnh `/tt ...` (hoặc tin thường gõ ngắn đã tách args):
    /// chạy handler rồi ghi file khi state đổi.
    pub fn handle(&mut self, input: TuTienInput<'_>) -> TuTienOutput {
        let out = handle_command(&mut self.state, input);
        if out.changed {
            self.persist();
        }
        out
    }
}

fn load_state_file(path: &std::path::Path) -> TuTienState {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return TuTienState::default();
    };
    match serde_json::from_str(&raw) {
        Ok(state) => state,
        Err(_) => {
            // File hỏng: giữ lại bản hỏng rồi bắt đầu rỗng (không ghi đè
            // mất dữ liệu — cùng mẫu ví tlmn).
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("corrupt.{secs}"));
            let _ = std::fs::rename(path, backup);
            TuTienState::default()
        }
    }
}

/// Store Tu Tiên toàn cục (một instance duy nhất cho cả process).
pub fn tutien_store() -> &'static Mutex<TuTienStore> {
    static STORE: std::sync::OnceLock<Mutex<TuTienStore>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| Mutex::new(TuTienStore::persisted()))
}

// ── Tin nhắn thường (gõ ngắn) ───────────────────────────────────────────────

/// Tin thường có phải lệnh Tu Tiên gõ ngắn không — CHỈ nhận khi đủ 3
/// điều kiện: game đang BẬT trong nhóm + người đó đã `tt join` +
/// tin khớp 1 từ khóa subcommand GĐ1 (hoặc `tt join`/`tt out`).
/// Mọi trường hợp khác → false, tin rơi xuống xử lý thường.
pub fn is_tutien_short_message(state: &TuTienState, thread_id: &str, uid: &str, text: &str) -> bool {
    if !state.is_enabled(thread_id) {
        return false;
    }
    parse_short_args(state, thread_id, uid, text).is_some()
}

/// Tách args gõ ngắn từ tin thường. Trả None khi không phải lệnh tt.
/// - `"tt join"` / `"tt out"` → `["join"]` / `["out"]` (không cần
///   short_mode trước đó — đây là cách bật/tắt nó).
/// - Từ khóa GĐ1 (`hoso`, `diemdanh`, `daohieu <tên>`...) → toàn bộ
///   token, chỉ khi người đó đã `tt join`.
pub fn parse_short_args(
    state: &TuTienState,
    thread_id: &str,
    uid: &str,
    text: &str,
) -> Option<Vec<String>> {
    let tokens: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
    let first = tokens.first()?.to_lowercase();
    if first == "tt" {
        let second = tokens.get(1).map(|s| s.to_lowercase());
        return match second.as_deref() {
            Some("join") => Some(vec!["join".to_string()]),
            Some("out") => Some(vec!["out".to_string()]),
            _ => None,
        };
    }
    if !state.short_mode(thread_id, uid) {
        return None;
    }
    if SHORT_KEYWORDS.contains(&first.as_str()) {
        return Some(tokens);
    }
    None
}

// ── Spec Canvas ─────────────────────────────────────────────────────────────

/// Spec JSON cho renderer Canvas `"tutien"` (layout cuối do thiết kế
/// đã duyệt quyết định; spec giữ ổn định để chỉ đổi renderer).
/// kind: menu | hd | hoso | linhcan | daohieu | diemdanh | notice.
pub fn tutien_canvas_spec(
    kind: &str,
    title: &str,
    subtitle: &str,
    game_on: bool,
    rows: Vec<(&str, String)>,
    lines: Vec<String>,
    data: serde_json::Value,
    caption: &str,
) -> serde_json::Value {
    serde_json::json!({
        "type": "tutien",
        "kind": kind,
        "title": title,
        "subtitle": subtitle,
        "gameOn": game_on,
        // GĐ1 chưa có Boss tự động / Đại chiến → trạng thái thật là TẮT.
        "bossAuto": false,
        "daiChien": false,
        "rows": rows.iter().map(|(l, v)| serde_json::json!({"label": l, "value": v})).collect::<Vec<_>>(),
        "lines": lines,
        // Dữ liệu THẬT cho renderer design (canvas/src/tutien.rs).
        "data": data,
        // Câu kèm thẻ (không có @Tên/JOHNTRAN ở đây — listen.rs gắn).
        "caption": caption,
    })
}

fn menu_spec(game_on: bool, players: usize) -> serde_json::Value {
    tutien_canvas_spec(
        "menu",
        "PHI THĂNG TIÊN GIỚI",
        "Bí tịch tu tiên • Lệnh /tt",
        game_on,
        vec![
            ("Trạng thái", if game_on { "ĐANG MỞ".to_string() } else { "ĐANG TẮT".to_string() }),
            ("Boss tự động", "TẮT".to_string()),
            ("Đại chiến 20h CN", "TẮT".to_string()),
        ],
        vec![
            "/tt hd — Cẩm nang tu tiên A–Z".to_string(),
            "/tt hoso — Xem hồ sơ đạo hữu".to_string(),
            "/tt linhcan — Xem Linh Căn Ngũ Hành".to_string(),
            "/tt daohieu [tên] — Đổi đạo hiệu (tối đa 12 ký tự)".to_string(),
            "/tt diemdanh — Điểm danh nhận Linh Thạch".to_string(),
            "/tt va — Vượt ải (thắng lên ải, +EXP + Linh Thạch)".to_string(),
            "/tt van — Quét nhanh ải (thưởng 70%, chờ 30 phút)".to_string(),
            "/tt tinhtoa — Tĩnh tọa nhận EXP theo giờ".to_string(),
            "/tt dk — Độ kiếp lên cảnh giới khi đủ EXP".to_string(),
            "tt join / tt out — Bật/tắt gõ lệnh ngắn".to_string(),
            "/tt on | off — Bật/tắt game (Admin bot hoặc QTV nhóm)".to_string(),
        ],
        serde_json::json!({ "players": players }),
        if game_on {
            "BÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đã mở! Gõ /tt <lệnh> để bắt đầu tu luyện."
        } else {
            "BÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đang tắt. Gõ /tt on để mở game."
        },
    )
}

fn hd_spec(game_on: bool) -> serde_json::Value {
    tutien_canvas_spec(
        "hd",
        "CẨM NANG TU TIÊN",
        "Phi Thăng Tiên Giới • A–Z",
        game_on,
        vec![],
        vec![
            "🌱 /tt hoso — tạo hồ sơ, nhận Linh Căn ngẫu nhiên.".to_string(),
            "⚡ Linh Căn: Kim · Mộc · Thủy · Hỏa · Thổ — tương sinh, tương khắc.".to_string(),
            "📿 /tt daohieu [tên] — đổi đạo hiệu, tối đa 12 ký tự.".to_string(),
            "📅 /tt diemdanh — mỗi ngày +100 Linh Thạch, chuỗi càng dài thưởng càng cao.".to_string(),
            "🏮 Cảnh giới: Luyện Khí → Trúc Cơ → Kim Đan → Nguyên Anh → Hóa Thần…".to_string(),
            "⚔️ /tt va — vượt ải: thắng lên ải, +EXP + Linh Thạch; thua chờ 5 phút.".to_string(),
            "⚡ /tt van — quét nhanh ải bằng lực chiến, thưởng 70%, chờ 30 phút.".to_string(),
            "🧘 /tt tinhtoa — ngồi thiền nhận EXP theo giờ (tối thiểu 1 giờ, tối đa 8 giờ/lần).".to_string(),
            "🌩️ /tt dk — đủ EXP chạm ngưỡng cảnh giới thì độ kiếp: thành công lên cảnh giới, thất bại mất 15% EXP dư + 10% Linh Thạch.".to_string(),
            "💎 Linh Thạch: tiền trong game, dùng cho tu luyện (mở ở GĐ sau).".to_string(),
            "⌨️ tt join rồi gõ hoso / diemdanh… không cần /tt; tt out để tắt.".to_string(),
            "🛡️ /tt on | off — bật/tắt game (Admin bot hoặc QTV nhóm).".to_string(),
        ],
        serde_json::Value::Null,
        "Cẩm nang Tu Tiên — cách chơi, cảnh giới, Linh Căn, điểm danh.",
    )
}

fn hoso_spec(p: &Player, game_on: bool) -> serde_json::Value {
    // Cấp hiệu dụng (kẹt tầng 9 khi chưa độ kiếp) — KHÔNG dùng
    // level_from_exp thẳng (đó là cấp tự nhiên, bỏ qua chốt cảnh giới).
    let level = p.level();
    let exp_in = p.exp_in_level();
    let (realm, tier) = realm_parts(level);
    tutien_canvas_spec(
        "hoso",
        "HỒ SƠ ĐẠO HỮU",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Đạo hữu", p.name.clone()),
            ("Đạo hiệu", p.dao_hieu.clone()),
            ("Linh Căn", format!("{} {}", p.linh_can.icon(), p.linh_can.name())),
            ("Cảnh giới", p.realm()),
            ("Cấp", format!("{level}  (EXP {exp_in}/{})", exp_to_next(level))),
            ("Linh Thạch", format!("{} 💎", crate::format_vi(p.linh_thach))),
            ("Lực chiến", crate::format_vi(p.power())),
            (
                "Điểm danh",
                if p.last_checkin.is_empty() {
                    format!("Chuỗi {} ngày", p.streak)
                } else {
                    format!("Chuỗi {} ngày • lần cuối {}", p.streak, p.last_checkin)
                },
            ),
        ],
        vec![],
        serde_json::json!({
            "name": p.name,
            "realm": realm,
            "tier": tier,
            "exp": exp_in,
            "exp_max": exp_to_next(level),
            "linh_can": format!("{} Linh Căn", p.linh_can.name()),
            "dao_hieu": p.dao_hieu,
            "linh_thach": p.linh_thach,
            "luc_chien": p.power(),
            // GĐ1 chưa có VIP → 0 (số thật, không bịa).
            "vip": 0,
        }),
        &format!("Hồ sơ đạo hữu {} — {}, lực chiến {}.", p.name, p.realm(), crate::format_vi(p.power())),
    )
}

fn linhcan_spec(state: &TuTienState, thread_id: &str, p: &Player, game_on: bool) -> serde_json::Value {
    let lc = p.linh_can;
    let elements: Vec<serde_json::Value> = linhcan_distribution(state, thread_id)
        .iter()
        .map(|(e, pct)| serde_json::json!({ "name": e.name(), "pct": pct }))
        .collect();
    tutien_canvas_spec(
        "linhcan",
        "LINH CĂN NGŨ HÀNH",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Linh Căn", format!("{} {}", lc.icon(), lc.name())),
            ("Tương sinh", format!("{} sinh {}", lc.name(), lc.sinh().name())),
            ("Tương khắc", format!("{} khắc {}", lc.name(), lc.khac().name())),
            ("Đạo hiệu", p.dao_hieu.clone()),
        ],
        vec![
            lc.desc().to_string(),
            "Kim sinh Thủy • Thủy sinh Mộc • Mộc sinh Hỏa • Hỏa sinh Thổ • Thổ sinh Kim.".to_string(),
            "Kim khắc Mộc • Mộc khắc Thổ • Thổ khắc Thủy • Thủy khắc Hỏa • Hỏa khắc Kim.".to_string(),
        ],
        serde_json::json!({
            "main": format!("{} Linh Căn", lc.name()),
            "elements": elements,
            "sinh": format!("{} sinh {}", lc.name(), lc.sinh().name()),
            "khac": format!("{} khắc {}", lc.name(), lc.khac().name()),
        }),
        &format!(
            "Linh căn của bạn: {} Linh Căn — {} sinh {}, khắc {}.",
            lc.name(),
            lc.name(),
            lc.sinh().name(),
            lc.khac().name()
        ),
    )
}

/// Thẻ vượt ải / quét nhanh (kind `"va"` / `"van"`): renderer
/// `tutien.rs::render_vuotai`. `fast` → zone ghi "Quét nhanh".
fn stage_spec(f: &StageFight, fast: bool, game_on: bool) -> serde_json::Value {
    let stage = f.stage_fought;
    let zone = if fast {
        format!("Ải {} — {} · Quét nhanh", stage, stage_zone_name(stage))
    } else {
        format!("Ải {} — {}", stage, stage_zone_name(stage))
    };
    let caption = if f.win {
        let mut c = format!(
            "{} ải {} thành công! +{} EXP · +{} Linh Thạch.",
            if fast { "Quét nhanh" } else { "Vượt" },
            stage,
            crate::format_vi(f.exp as i64),
            crate::format_vi(f.lt),
        );
        if f.leveled_up {
            c.push_str(&format!(" Lên cấp {}!", f.new_level));
        }
        c
    } else {
        format!(
            "{} ải {} thất bại — quái {} quá mạnh. +{} EXP an ủi, thử lại sau {} phút nhé.",
            if fast { "Quét nhanh" } else { "Vượt" },
            stage,
            stage_monster_name(stage),
            f.exp,
            VA_LOSE_COOLDOWN_MS / 60_000,
        )
    };
    tutien_canvas_spec(
        if fast { "van" } else { "va" },
        if fast { "QUÉT NHANH" } else { "VƯỢT ẢI" },
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Quái thủ", stage_monster_name(stage).to_string()),
            ("Lực chiến quái", crate::format_vi(stage_difficulty(stage))),
        ],
        vec![],
        serde_json::json!({
            "zone": zone,
            "monster": stage_monster_name(stage),
            "monster_power": stage_difficulty(stage),
            "reward_exp": f.exp,
            "reward_lt": f.lt,
            "win": f.win,
            "rounds": f.rounds,
        }),
        &caption,
    )
}

/// Thẻ tĩnh tọa (kind `"tinhtoa"`): renderer `tutien.rs::render_tinhtoa`.
fn tinhtoa_spec(hours: u32, exp: u64, rate: u64, leveled_up: bool, new_level: u32, game_on: bool) -> serde_json::Value {
    let mut caption = format!("Tĩnh tọa {hours} giờ — +{exp} EXP ({rate} EXP/giờ).");
    if leveled_up {
        caption.push_str(&format!(" Lên cấp {new_level}!"));
    }
    tutien_canvas_spec(
        "tinhtoa",
        "TĨNH TỌA TU LUYỆN",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "hours": hours,
            "exp_gained": exp,
            "rate_per_hour": rate,
        }),
        &caption,
    )
}

/// Thẻ độ kiếp (kind `"dk"`): renderer `tutien.rs::render_dokiep`.
/// Thành công → spec mang `"gif": "do-kiep"` để adapter gửi kèm GIF
/// sét đánh qua đường GIF riêng (không chặn thẻ chính).
fn dk_spec(
    old_realm: &str,
    new_realm: &str,
    success: bool,
    strikes: u32,
    chance: f64,
    lost_exp: u64,
    lost_lt: i64,
    game_on: bool,
) -> serde_json::Value {
    let caption = if success {
        format!(
            "Độ kiếp thành công! {old_realm} → {new_realm} — thiên đạo đã công nhận, lực chiến tăng vọt!"
        )
    } else {
        format!(
            "Độ kiếp thất bại (tỉ lệ {:.0}%) — mất {lost_exp} EXP · {lost_lt} Linh Thạch. Cày thêm EXP rồi thử lại sau {} phút.",
            chance * 100.0,
            DK_FAIL_COOLDOWN_MS / 60_000,
        )
    };
    let mut spec = tutien_canvas_spec(
        "dk",
        "ĐỘ KIẾP",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "old_realm": old_realm,
            "new_realm": new_realm,
            "success": success,
            "strikes": strikes,
        }),
        &caption,
    );
    if success {
        spec["gif"] = serde_json::json!("do-kiep");
    }
    spec
}

fn cooldown_notice(title: &str, what: &str, remaining_ms: u64, game_on: bool) -> serde_json::Value {
    let secs = remaining_ms.div_ceil(1000);
    let (mins, s) = (secs / 60, secs % 60);
    let wait = if mins > 0 {
        format!("{mins} phút {s:02} giây")
    } else {
        format!("{s} giây")
    };
    notice_spec(title, game_on, vec![format!("{what} — chờ thêm {wait} nữa nhé.")])
}

// ── Handler lệnh ────────────────────────────────────────────────────────────

/// Dữ liệu đầu vào cho một lần gọi lệnh `/tt ...` (hoặc tin gõ ngắn).
#[derive(Debug, Clone)]
pub struct TuTienInput<'a> {
    pub thread_id: &'a str,
    pub uid: &'a str,
    /// Tên hiển thị của người gọi (dName).
    pub name: &'a str,
    /// Tham số sau `/tt` (đã tách từ; đường tin thường có thể còn
    /// token "tt" ở đầu — handler tự bỏ).
    pub args: Vec<String>,
    /// Người gọi có quyền bật/tắt game không (admin bot role 2 HOẶC
    /// QTV nhóm — router/adapter xác minh trước, như /mybank).
    pub can_toggle: bool,
    /// Thời gian hiện tại (ms epoch) — dùng cho điểm danh theo ngày.
    pub now_ms: u64,
}

/// Một câu trả lời của Tu Tiên.
#[derive(Debug, Clone)]
pub enum TuTienReply {
    /// Thẻ Canvas (renderer `"tutien"`).
    Card(serde_json::Value),
    /// Im lặng — không gửi gì (game TẮT, hoặc lệnh không làm gì).
    None,
}

/// Kết quả một lần xử lý: câu trả lời + state có đổi không (để ghi file).
#[derive(Debug, Clone)]
pub struct TuTienOutput {
    pub reply: TuTienReply,
    pub changed: bool,
}

impl TuTienOutput {
    fn card(spec: serde_json::Value, changed: bool) -> Self {
        TuTienOutput { reply: TuTienReply::Card(spec), changed }
    }
    fn none(changed: bool) -> Self {
        TuTienOutput { reply: TuTienReply::None, changed }
    }
}

fn notice_spec(title: &str, game_on: bool, lines: Vec<String>) -> serde_json::Value {
    let caption = if let Some(first) = lines.first() {
        format!("{title} — {first}")
    } else {
        title.to_string()
    };
    tutien_canvas_spec(
        "notice",
        title,
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        lines,
        serde_json::Value::Null,
        &caption,
    )
}

/// Thẻ đạo hiệu (xem): tên + ý nghĩa + hiệu quả (GĐ1 chưa có hiệu quả
/// cộng thêm — ghi thật, không bịa số).
fn daohieu_spec(p: &Player, game_on: bool) -> serde_json::Value {
    tutien_canvas_spec(
        "daohieu",
        "ĐẠO HIỆU",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![("Đạo hiệu hiện tại", p.dao_hieu.clone())],
        vec!["Đổi đạo hiệu: /tt daohieu [tên mới] — tối đa 12 ký tự.".to_string()],
        serde_json::json!({
            "name": p.dao_hieu,
            "meaning": format!("Đạo hiệu của {} — danh xưng đạo hữu trong tiên giới.", p.name),
            "bonus": "Chưa có hiệu quả cộng thêm — mở ở giai đoạn sau.",
        }),
        &format!("Đạo hiệu: {}.", p.dao_hieu),
    )
}

/// Thẻ điểm danh: chuỗi + thưởng hôm nay + tuần này (T2→CN) + đã nhận chưa.
fn diemdanh_spec(p: &Player, out: &CheckinOutcome, week: [bool; 7], game_on: bool) -> serde_json::Value {
    let caption = if out.already {
        format!("Đã điểm danh hôm nay — chuỗi {} ngày.", out.streak)
    } else {
        let mut c = format!(
            "Điểm danh ngày {} liên tiếp! +{} Linh Thạch đã về túi.",
            out.streak,
            crate::format_vi(out.reward)
        );
        if out.leveled_up {
            c.push_str(&format!(" Lên cấp {}!", out.new_level));
        }
        c
    };
    tutien_canvas_spec(
        "diemdanh",
        if out.already { "ĐÃ ĐIỂM DANH" } else { "ĐIỂM DANH THÀNH CÔNG" },
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Chuỗi điểm danh", format!("{} ngày", out.streak)),
            ("Linh Thạch", format!("{} 💎", crate::format_vi(p.linh_thach))),
        ],
        if out.already {
            vec!["Hôm nay bạn đã điểm danh rồi — mai quay lại nhé.".to_string()]
        } else {
            let mut lines = vec![
                format!("+{} Linh Thạch 💎 (chuỗi {} ngày)", crate::format_vi(out.reward), out.streak),
                format!("Tổng Linh Thạch: {} 💎", crate::format_vi(p.linh_thach)),
            ];
            if out.leveled_up {
                lines.push(format!("🎉 LÊN CẤP {} — {}!", out.new_level, p.realm()));
            }
            lines
        },
        serde_json::json!({
            "streak": out.streak,
            "today_reward": out.reward,
            "week": week,
            "claimed_today": out.already,
        }),
        &caption,
    )
}

/// Xử lý `/tt ...` — GĐ1. Trả `TuTienReply::None` khi im lặng:
/// game TẮT (trừ menu/hd/on), `/tt off` khi đã TẮT.
pub fn handle_command(state: &mut TuTienState, input: TuTienInput<'_>) -> TuTienOutput {
    let TuTienInput { thread_id, uid, name, args, can_toggle, now_ms } = input;
    // Đường tin thường còn token "tt" ở đầu ("tt join") — bỏ đi.
    let mut args: Vec<String> = args;
    if args.first().map(|a| a.eq_ignore_ascii_case("tt")).unwrap_or(false) {
        args.remove(0);
    }
    let game_on = state.is_enabled(thread_id);
    let first = args.first().map(|a| a.to_lowercase()).unwrap_or_default();

    match first.as_str() {
        "" => TuTienOutput::card(menu_spec(game_on, state.player_count(thread_id)), false),
        "hd" => TuTienOutput::card(hd_spec(game_on), false),
        "on" | "off" => {
            if !can_toggle {
                return TuTienOutput::card(
                    notice_spec(
                        "⛔ KHÔNG CÓ QUYỀN",
                        game_on,
                        vec!["Chỉ Admin bot hoặc QTV nhóm mới bật/tắt được game Tu Tiên.".to_string()],
                    ),
                    false,
                );
            }
            let want_on = first == "on";
            if want_on == game_on {
                // Đã đúng trạng thái: on → xác nhận lại; off → im lặng
                // (như /bot off trong nhóm đã tắt).
                if want_on {
                    return TuTienOutput::card(
                        notice_spec(
                            "✅ GAME ĐANG BẬT",
                            true,
                            vec!["Game Tu Tiên đã bật trong nhóm này rồi.".to_string()],
                        ),
                        false,
                    );
                }
                return TuTienOutput::none(false);
            }
            state.set_enabled(thread_id, want_on);
            TuTienOutput::card(
                notice_spec(
                    if want_on { "✅ ĐÃ BẬT GAME" } else { "🚫 ĐÃ TẮT GAME" },
                    want_on,
                    vec![if want_on {
                        "Phi Thăng Tiên Giới đã mở trong nhóm này. Gõ /tt để xem bí tịch.".to_string()
                    } else {
                        "Game Tu Tiên đã tắt trong nhóm này.".to_string()
                    }],
                ),
                true,
            )
        }
        "join" | "out" => {
            if !game_on {
                return TuTienOutput::none(false);
            }
            let on = first == "join";
            state.set_short_mode(thread_id, uid, name, on);
            TuTienOutput::card(
                notice_spec(
                    if on { "⌨️ ĐÃ BẬT GÕ NGẮN" } else { "⌨️ ĐÃ TẮT GÕ NGẮN" },
                    true,
                    vec![if on {
                        "Giờ bạn gõ hoso / diemdanh / linhcan… không cần /tt nữa. Gõ tt out để tắt.".to_string()
                    } else {
                        "Đã tắt gõ ngắn — muốn dùng lệnh thì gõ /tt … như thường.".to_string()
                    }],
                ),
                true,
            )
        }
        "va" | "van" | "tinhtoa" | "dk" => {
            if !game_on {
                return TuTienOutput::none(false);
            }
            // Roll ngẫu nhiên cho va/van/dk (test dùng va_attempt /
            // dk_attempt trực tiếp với roll cố định).
            let roll: f64 = rand::thread_rng().gen();
            match first.as_str() {
                "va" => match va_attempt(state, thread_id, uid, name, now_ms, roll) {
                    StageResult::Fought(f) => {
                        TuTienOutput::card(stage_spec(&f, false, true), true)
                    }
                    StageResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("⏳ ĐANG HỒI SỨC", "Vừa thua trận, đạo hữu đang hồi sức", remaining_ms, true),
                        false,
                    ),
                },
                "van" => match van_attempt(state, thread_id, uid, name, now_ms, roll) {
                    StageResult::Fought(f) => {
                        TuTienOutput::card(stage_spec(&f, true, true), true)
                    }
                    StageResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("⏳ ĐANG QUÉT DỞ", "Quét nhanh đang hồi chiêu", remaining_ms, true),
                        false,
                    ),
                },
                "tinhtoa" => match meditation_claim(state, thread_id, uid, name, now_ms) {
                    MeditationResult::Claimed { hours, exp, rate, leveled_up, new_level } => {
                        TuTienOutput::card(tinhtoa_spec(hours, exp, rate, leveled_up, new_level, true), true)
                    }
                    MeditationResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("🧘 ĐANG NHẬP ĐỊNH", "Linh khí chưa tụ đủ, ngồi thiền thêm chút nữa", remaining_ms, true),
                        false,
                    ),
                },
                _ => match dk_attempt(state, thread_id, uid, name, now_ms, roll) {
                    DkResult::Success { old_realm, new_realm, chance, strikes, .. } => {
                        TuTienOutput::card(
                            dk_spec(&old_realm, &new_realm, true, strikes, chance, 0, 0, true),
                            true,
                        )
                    }
                    DkResult::Fail { old_realm, chance, strikes, lost_exp, lost_lt } => {
                        TuTienOutput::card(
                            dk_spec(&old_realm, &old_realm, false, strikes, chance, lost_exp, lost_lt, true),
                            true,
                        )
                    }
                    DkResult::NotReady { need_exp } => TuTienOutput::card(
                        notice_spec(
                            "🌩️ CHƯA TỚI LÚC ĐỘ KIẾP",
                            true,
                            vec![
                                format!("Cần thêm {} EXP nữa mới chạm ngưỡng lên cảnh giới.", crate::format_vi(need_exp as i64)),
                                "Cày thêm bằng /tt va, /tt tinhtoa hoặc /tt diemdanh rồi quay lại.".to_string(),
                            ],
                        ),
                        false,
                    ),
                    DkResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("🌩️ KIẾP LÔI CHƯA TAN", "Vừa độ kiếp thất bại, kinh mạch đang hồi phục", remaining_ms, true),
                        false,
                    ),
                },
            }
        }
        "hoso" | "linhcan" | "daohieu" | "diemdanh" => {
            if !game_on {
                // Game TẮT → im lặng hoàn toàn (live test: /tt off rồi
                // gõ /tt hoso phải im/không chạy).
                return TuTienOutput::none(false);
            }
            match first.as_str() {
                "hoso" => {
                    let is_new = state.get(thread_id, uid).is_none();
                    let p = state.get_or_create(thread_id, uid, name).clone();
                    TuTienOutput::card(hoso_spec(&p, true), is_new)
                }
                "linhcan" => {
                    let is_new = state.get(thread_id, uid).is_none();
                    let p = state.get_or_create(thread_id, uid, name).clone();
                    TuTienOutput::card(linhcan_spec(state, thread_id, &p, true), is_new)
                }
                "daohieu" => {
                    if args.len() < 2 {
                        let is_new = state.get(thread_id, uid).is_none();
                        let p = state.get_or_create(thread_id, uid, name).clone();
                        return TuTienOutput::card(daohieu_spec(&p, true), is_new);
                    }
                    let raw = args[1..].join(" ");
                    // set_dao_hieu tạo hồ sơ trước khi validate → lần
                    // đổi lỗi vẫn có thể tạo hồ sơ mới, phải ghi file.
                    let is_new = state.get(thread_id, uid).is_none();
                    match set_dao_hieu(state, thread_id, uid, name, &raw) {
                        Ok(new) => TuTienOutput::card(
                            notice_spec(
                                "✅ ĐÃ ĐỔI ĐẠO HIỆU",
                                true,
                                vec![format!("Đạo hiệu mới của bạn: {new}")],
                            ),
                            true,
                        ),
                        Err("too_long") => TuTienOutput::card(
                            notice_spec(
                                "⚠️ ĐẠO HIỆU QUÁ DÀI",
                                true,
                                vec!["Đạo hiệu tối đa 12 ký tự. Thử tên ngắn hơn.".to_string()],
                            ),
                            is_new,
                        ),
                        Err("bad_chars") => TuTienOutput::card(
                            notice_spec(
                                "⚠️ ĐẠO HIỆU KHÔNG HỢP LỆ",
                                true,
                                vec!["Đạo hiệu chỉ gồm chữ, số và khoảng trắng.".to_string()],
                            ),
                            is_new,
                        ),
                        Err(_) => TuTienOutput::card(
                            notice_spec(
                                "⚠️ ĐẠO HIỆU TRỐNG",
                                true,
                                vec!["Gõ /tt daohieu [tên mới] để đặt đạo hiệu.".to_string()],
                            ),
                            is_new,
                        ),
                    }
                }
                _ => {
                    // diemdanh
                    let out = checkin(state, thread_id, uid, name, now_ms);
                    let p = state.get(thread_id, uid).expect("vừa điểm danh phải có hồ sơ").clone();
                    let week = week_checkins(&p, now_ms);
                    TuTienOutput::card(diemdanh_spec(&p, &out, week, true), !out.already)
                }
            }
        }
        // Lệnh lạ → về menu (không im lặng, không báo lỗi text).
        _ => TuTienOutput::card(menu_spec(game_on, state.player_count(thread_id)), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(thread: &'a str, uid: &'a str, args: &[&str], can_toggle: bool, now_ms: u64) -> TuTienInput<'a> {
        TuTienInput {
            thread_id: thread,
            uid,
            name: "Tester",
            args: args.iter().map(|s| s.to_string()).collect(),
            can_toggle,
            now_ms,
        }
    }

    fn run(state: &mut TuTienState, thread: &str, uid: &str, args: &[&str], now_ms: u64) -> TuTienOutput {
        handle_command(state, input(thread, uid, args, true, now_ms))
    }

    // 2026-11-30 08:00 +07 ≈ epoch ms.
    const T0: u64 = 1_764_478_800_000;
    const DAY: u64 = 86_400_000;

    #[test]
    fn tao_ho_so_random_linh_can_mac_dinh_dung() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let out = run(&mut st, "g1", "u1", &["hoso"], T0);
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        let p = st.get("g1", "u1").unwrap();
        assert_eq!(p.linh_thach, 0);
        assert_eq!(p.level(), 1);
        assert_eq!(p.realm(), "Luyện Khí tầng 1");
        assert_eq!(p.dao_hieu, p.linh_can.default_dao_hieu());
        assert!(!p.dao_hieu.is_empty());
    }

    #[test]
    fn diemdanh_mot_lan_moi_ngay_lan_2_bi_chan() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let first = run(&mut st, "g1", "u1", &["diemdanh"], T0);
        assert!(matches!(first.reply, TuTienReply::Card(_)));
        assert_eq!(st.get("g1", "u1").unwrap().streak, 1);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 100);
        // Lần 2 cùng ngày: bị chặn, không cộng thêm.
        let second = run(&mut st, "g1", "u1", &["diemdanh"], T0 + 3_600_000);
        assert!(matches!(second.reply, TuTienReply::Card(_)));
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 100);
        assert_eq!(st.get("g1", "u1").unwrap().streak, 1);
        // Hôm sau: chuỗi tăng, thưởng chuỗi +10.
        let third = run(&mut st, "g1", "u1", &["diemdanh"], T0 + DAY);
        assert!(matches!(third.reply, TuTienReply::Card(_)));
        assert_eq!(st.get("g1", "u1").unwrap().streak, 2);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 210);
        // Ngắt chuỗi 2 ngày: chuỗi về 1.
        let _fourth = run(&mut st, "g1", "u1", &["diemdanh"], T0 + 3 * DAY);
        assert_eq!(st.get("g1", "u1").unwrap().streak, 1);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 310);
    }

    #[test]
    fn on_off_theo_nhom_nhom_a_khong_anh_huong_nhom_b() {
        let mut st = TuTienState::default();
        assert!(!st.is_enabled("gA"));
        assert!(!st.is_enabled("gB"));
        run(&mut st, "gA", "admin", &["on"], T0);
        assert!(st.is_enabled("gA"));
        assert!(!st.is_enabled("gB"));
        // Nhóm B đang TẮT: hoso im lặng.
        let out = run(&mut st, "gB", "u1", &["hoso"], T0);
        assert!(matches!(out.reply, TuTienReply::None));
        // Nhóm A đang BẬT: hoso ra thẻ.
        let out = run(&mut st, "gA", "u1", &["hoso"], T0);
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        // Tắt nhóm A → hoso im lặng; off lần nữa cũng im lặng.
        run(&mut st, "gA", "admin", &["off"], T0);
        assert!(!st.is_enabled("gA"));
        let out = run(&mut st, "gA", "u1", &["hoso"], T0);
        assert!(matches!(out.reply, TuTienReply::None));
        let out = run(&mut st, "gA", "admin", &["off"], T0);
        assert!(matches!(out.reply, TuTienReply::None));
    }

    #[test]
    fn on_off_khong_quyen_bi_chan_bang_the() {
        let mut st = TuTienState::default();
        let out = handle_command(&mut st, input("g1", "u1", &["on"], false, T0));
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        assert!(!st.is_enabled("g1"));
    }

    #[test]
    fn go_ngan_chi_nhan_khi_du_3_dieu_kien() {
        let mut st = TuTienState::default();
        // Game TẮT: tt join cũng không nhận.
        assert!(!is_tutien_short_message(&st, "g1", "u1", "tt join"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "hoso"));
        st.set_enabled("g1", true);
        // Game BẬT nhưng chưa join: từ khóa thường không nhận...
        assert!(!is_tutien_short_message(&st, "g1", "u1", "hoso"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "diemdanh"));
        // ...nhưng "tt join" nhận.
        assert!(is_tutien_short_message(&st, "g1", "u1", "tt join"));
        assert_eq!(parse_short_args(&st, "g1", "u1", "tt join").unwrap(), vec!["join".to_string()]);
        run(&mut st, "g1", "u1", &["join"], T0);
        assert!(st.short_mode("g1", "u1"));
        // Đã join: từ khóa GĐ1 nhận, từ lạ không nhận.
        assert!(is_tutien_short_message(&st, "g1", "u1", "hoso"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "diemdanh"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "daohieu Tieu Dao"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "hello"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "bxh"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "shop"));
        // Người khác chưa join thì không nhận.
        assert!(!is_tutien_short_message(&st, "g1", "u2", "hoso"));
        // tt out tắt gõ ngắn.
        assert!(is_tutien_short_message(&st, "g1", "u1", "tt out"));
        run(&mut st, "g1", "u1", &["out"], T0);
        assert!(!st.short_mode("g1", "u1"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "hoso"));
    }

    #[test]
    fn dao_hieu_toi_da_12_ky_tu_va_loc_ky_tu_la() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Quá dài → lỗi, giữ nguyên.
        let out = run(&mut st, "g1", "u1", &["daohieu", "MotCaiTenRatLaDai"], T0);
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        assert_ne!(st.get("g1", "u1").unwrap().dao_hieu, "MotCaiTenRatLaDai");
        // Ký tự lạ → lỗi.
        assert!(set_dao_hieu(&mut st, "g1", "u1", "Tester", "abc@@@").is_err());
        // Tên hợp lệ (đúng 12 ký tự, có dấu) → đổi được.
        assert_eq!(set_dao_hieu(&mut st, "g1", "u1", "Tester", "Vô Danh Tiên").unwrap(), "Vô Danh Tiên");
        assert_eq!(st.get("g1", "u1").unwrap().dao_hieu, "Vô Danh Tiên");
    }

    #[test]
    fn canh_gioi_theo_level() {
        assert_eq!(realm_name(1), "Luyện Khí tầng 1");
        assert_eq!(realm_name(9), "Luyện Khí tầng 9");
        assert_eq!(realm_name(10), "Trúc Cơ tầng 1");
        assert_eq!(realm_name(20), "Kim Đan tầng 1");
        assert_eq!(realm_name(30), "Nguyên Anh tầng 1");
        assert_eq!(realm_name(60), "Đại Thừa tầng 1");
        // EXP: level 1 cần 100 để lên 2; 100 EXP → level 2.
        assert_eq!(level_from_exp(0), (1, 0));
        assert_eq!(level_from_exp(99), (1, 99));
        assert_eq!(level_from_exp(100), (2, 0));
        assert_eq!(level_from_exp(300), (3, 0));
    }

    #[test]
    fn menu_hien_trang_thai_that_cua_nhom() {
        let mut st = TuTienState::default();
        // Game TẮT: menu vẫn ra thẻ (để xem trạng thái + bật).
        let out = run(&mut st, "g1", "u1", &[], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["kind"], "menu");
                assert_eq!(spec["gameOn"], false);
                assert_eq!(spec["bossAuto"], false);
                assert_eq!(spec["daiChien"], false);
                assert_eq!(spec["title"], "PHI THĂNG TIÊN GIỚI");
            }
            TuTienReply::None => panic!("menu phải ra thẻ kể cả khi game TẮT"),
        }
    }

    #[test]
    fn store_ghi_doc_file_json() {
        let dir = std::env::temp_dir().join(format!("jt-tt-test-{}-{}", std::process::id(), rand::thread_rng().gen::<u32>()));
        let path = dir.join("tutien.json");
        let mut store = TuTienStore::with_file(&path);
        store.handle(input("g1", "admin", &["on"], true, T0));
        store.handle(input("g1", "u1", &["diemdanh"], true, T0));
        assert!(path.exists());
        // Nạp lại từ file: trạng thái + hồ sơ còn nguyên.
        let fresh = TuTienStore::with_file(&path);
        assert!(fresh.state().is_enabled("g1"));
        let p = fresh.state().get("g1", "u1").unwrap();
        assert_eq!(p.linh_thach, 100);
        assert_eq!(p.streak, 1);
        // File hỏng: giữ bản hỏng, bắt đầu rỗng.
        std::fs::write(&path, "{khong phai json").unwrap();
        let broken = TuTienStore::with_file(&path);
        assert!(!broken.state().is_enabled("g1"));
        assert!(broken.state().get("g1", "u1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn realm_parts_tach_ten_va_tang() {
        assert_eq!(realm_parts(1), ("Luyện Khí", 1));
        assert_eq!(realm_parts(9), ("Luyện Khí", 9));
        assert_eq!(realm_parts(10), ("Trúc Cơ", 1));
        assert_eq!(realm_parts(60), ("Đại Thừa", 1));
    }

    #[test]
    fn tuan_diem_danh_tinh_tu_thu_hai_saigon() {
        // 2026-11-30 là thứ 2 (12:00 +07) — tuần T2 30/11 → CN 06/12.
        let now_ms = 1_796_014_800_000u64;
        let mut p = Player::default();
        p.recent_checkins = vec![
            "2026-11-30".to_string(), // T2
            "2026-12-02".to_string(), // T4
            "2026-12-06".to_string(), // CN
            "2026-11-29".to_string(), // CN tuần trước — không tính
        ];
        assert_eq!(
            week_checkins(&p, now_ms),
            [true, false, true, false, false, false, true]
        );
    }

    #[test]
    fn ti_le_linh_can_dem_theo_nhom() {
        let mut st = TuTienState::default();
        let mut a = Player::default();
        a.linh_can = LinhCan::Kim;
        let mut b = Player::default();
        b.linh_can = LinhCan::Kim;
        let mut c = Player::default();
        c.linh_can = LinhCan::Hoa;
        let mut d = Player::default();
        d.linh_can = LinhCan::Moc;
        st.players.insert("g1:u1".to_string(), a);
        st.players.insert("g1:u2".to_string(), b);
        st.players.insert("g1:u3".to_string(), c);
        st.players.insert("g2:u1".to_string(), d);
        let dist = linhcan_distribution(&st, "g1");
        // Kim 2/3 → 67%, Hỏa 1/3 → 33%, còn lại 0; nhóm g2 không ảnh hưởng.
        assert_eq!(dist[0], (LinhCan::Kim, 67));
        assert_eq!(dist[1], (LinhCan::Moc, 0));
        assert_eq!(dist[3], (LinhCan::Hoa, 33));
        assert_eq!(st.player_count("g1"), 3);
        assert_eq!(st.player_count("g2"), 1);
    }

    #[test]
    fn recent_checkins_chi_giu_14_ngay_gan_nhat() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let day = 86_400_000u64;
        let t0 = 1_796_014_800_000u64; // 2026-11-30 12:00 +07
        for i in 0..15u64 {
            let out = checkin(&mut st, "g1", "u1", "Tester", t0 + i * day);
            assert!(!out.already);
        }
        let p = st.get("g1", "u1").unwrap();
        assert_eq!(p.streak, 15);
        assert_eq!(p.recent_checkins.len(), 14);
        assert_eq!(p.recent_checkins.first().unwrap(), "2026-12-01");
        assert_eq!(p.recent_checkins.last().unwrap(), "2026-12-14");
    }

    // ── GĐ2 ──────────────────────────────────────────────────────────────

    #[test]
    fn cong_thuc_exp_luc_chien_dung_chung() {
        assert_eq!(total_exp_to_level(1), 0);
        assert_eq!(total_exp_to_level(2), 100);
        assert_eq!(total_exp_to_level(10), 4500);
        assert_eq!(breakthrough_cap(0), 9);
        assert_eq!(breakthrough_cap(1), 9);
        assert_eq!(breakthrough_cap(2), 19);
        // 4500 EXP = vừa chạm ngưỡng lên cấp 10 nhưng chưa độ kiếp → kẹt 9.
        assert_eq!(level_and_exp_capped(4500, 1), (9, 900));
        assert_eq!(level_and_exp_capped(4499, 1), (9, 899));
        assert!(!needs_breakthrough(4499, 1));
        assert!(needs_breakthrough(4500, 1));
        assert_eq!(exp_to_breakthrough(4400, 1), 100);
        assert_eq!(exp_to_breakthrough(4500, 1), 0);
        assert_eq!(power_of_full(1, 0, 1), 100);
        assert_eq!(power_of_full(1, 0, 2), 120);
        assert_eq!(power_of_full(2, 3, 1), 100 + 50 + 15);
        assert_eq!(stage_difficulty(1), 70);
        assert_eq!(stage_difficulty(2), 115);
        assert!((va_win_chance(100, 1) - 0.55).abs() < 1e-9);
        assert!((va_win_chance(70, 1) - 0.5).abs() < 1e-9);
        assert!(va_win_chance(0, 1) >= 0.05);
        assert!(va_win_chance(100_000, 1) <= 0.95);
        assert_eq!(va_reward(1), (65, 40));
        assert_eq!(va_reward(2), (80, 50));
        assert_eq!(van_reward(1), (45, 28));
        assert_eq!(meditation_rate_per_hour(1), 60);
        assert_eq!(meditation_rate_per_hour(9), 140);
        // Luyện Khí tầng 9, lực chiến 500 → 45% + 18% + 5% + 2% = 70%.
        assert!((dk_success_chance(9, 500) - 0.70).abs() < 1e-9);
        assert!(dk_success_chance(1, 100) >= 0.30);
        assert!(dk_success_chance(9, 100_000) <= 0.90);
    }

    #[test]
    fn cap_canh_gioi_ket_cap_o_tang_9() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let p = st.get_or_create("g1", "u1", "Tester");
        p.exp = 4500;
        assert_eq!(p.natural_level(), 10);
        assert_eq!(p.level(), 9);
        assert_eq!(p.exp_in_level(), 900);
        assert_eq!(p.realm(), "Luyện Khí tầng 9");
        assert!(p.needs_breakthrough());
    }

    #[test]
    fn va_thang_len_ai_thuong_day_du() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // roll 0.0 < tỉ lệ thắng 55% → thắng ải 1.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        let StageResult::Fought(f) = r else { panic!("phai danh duoc") };
        assert!(f.win);
        assert_eq!((f.stage_fought, f.new_stage), (1, 2));
        assert_eq!((f.exp, f.lt), (65, 40));
        assert!(!f.leveled_up);
        let p = st.get("g1", "u1").unwrap();
        assert_eq!(p.stage_no(), 2);
        assert_eq!(p.exp, 65);
        assert_eq!(p.linh_thach, 40);
        // Thắng ải 2 (roll 0.0): +80 EXP → tổng 145, lên cấp 2.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        let StageResult::Fought(f) = r else { panic!("phai danh duoc") };
        assert!(f.win);
        assert!(f.leveled_up);
        assert_eq!(f.new_level, 2);
        assert_eq!(st.get("g1", "u1").unwrap().stage_no(), 3);
    }

    #[test]
    fn va_thua_an_ui_va_cooldown_5_phut() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // roll 0.999 > 55% → thua: +5 EXP an ủi, ải không đổi.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0, 0.999);
        let StageResult::Fought(f) = r else { panic!("phai danh duoc") };
        assert!(!f.win);
        assert_eq!((f.exp, f.lt), (VA_CONSOLATION_EXP, 0));
        assert_eq!(st.get("g1", "u1").unwrap().stage_no(), 1);
        assert_eq!(st.get("g1", "u1").unwrap().exp, 5);
        // Đánh lại ngay → bị chặn, còn ~5 phút.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        match r {
            StageResult::Cooldown { remaining_ms } => {
                assert!(remaining_ms > 290_000 && remaining_ms <= VA_LOSE_COOLDOWN_MS);
            }
            _ => panic!("phai bi cooldown"),
        }
        // Hết 5 phút → đánh lại được.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0 + VA_LOSE_COOLDOWN_MS + 1, 0.0);
        assert!(matches!(r, StageResult::Fought(_)));
    }

    #[test]
    fn van_thuong_70_va_cooldown_rieng_30_phut() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Quét nhanh thắng: thưởng 70% (45 EXP, 28 LT), lên ải 2.
        let r = van_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        let StageResult::Fought(f) = r else { panic!("phai quet duoc") };
        assert!(f.win);
        assert_eq!((f.exp, f.lt), (45, 28));
        assert_eq!(f.rounds, 1);
        assert_eq!(st.get("g1", "u1").unwrap().stage_no(), 2);
        // Quét lại ngay → cooldown 30 phút.
        let r = van_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        match r {
            StageResult::Cooldown { remaining_ms } => {
                assert!(remaining_ms > VAN_COOLDOWN_MS - 60_000);
            }
            _ => panic!("phai bi cooldown van"),
        }
        // Cooldown van RIÊNG: /tt va vẫn đánh được ngay.
        let r = va_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        assert!(matches!(r, StageResult::Fought(_)));
    }

    #[test]
    fn tinhtoa_lan_dau_1_gio_lan_2_cooldown_cap_8_gio() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let hour = 3_600_000u64;
        // Lần đầu: tính 1 giờ, 60 EXP (cấp 1: 50 + 10).
        let r = meditation_claim(&mut st, "g1", "u1", "Tester", T0);
        match r {
            MeditationResult::Claimed { hours, exp, rate, .. } => {
                assert_eq!((hours, exp, rate), (1, 60, 60));
            }
            _ => panic!("lan dau phai nhan duoc"),
        }
        // 30 phút sau → cooldown, còn 30 phút.
        let r = meditation_claim(&mut st, "g1", "u1", "Tester", T0 + 30 * 60_000);
        match r {
            MeditationResult::Cooldown { remaining_ms } => {
                assert_eq!(remaining_ms, 30 * 60_000);
            }
            _ => panic!("phai bi cooldown"),
        }
        // 3 giờ sau lần đầu → 3 giờ, 180 EXP.
        let r = meditation_claim(&mut st, "g1", "u1", "Tester", T0 + 3 * hour);
        match r {
            MeditationResult::Claimed { hours, exp, .. } => {
                assert_eq!((hours, exp), (3, 180));
            }
            _ => panic!("phai nhan duoc"),
        }
        // 10 giờ sau lần trước → cap 8 giờ. Lúc này đã lên cấp 2
        // (60 + 180 = 240 EXP) nên rate là 50 + 2×10 = 70 EXP/giờ.
        let r = meditation_claim(&mut st, "g1", "u1", "Tester", T0 + 13 * hour);
        match r {
            MeditationResult::Claimed { hours, exp, .. } => {
                assert_eq!((hours, exp), (8, 560));
            }
            _ => panic!("phai nhan duoc"),
        }
    }

    #[test]
    fn dk_chua_du_exp_bao_thieu() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let r = dk_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        match r {
            DkResult::NotReady { need_exp } => assert_eq!(need_exp, 4500),
            _ => panic!("phai bao chua du EXP"),
        }
    }

    #[test]
    fn dk_thanh_cong_len_canh_gioi_dung_nguong() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let p = st.get_or_create("g1", "u1", "Tester");
        p.exp = 4500;
        assert_eq!(p.realm(), "Luyện Khí tầng 9");
        // roll 0.0 < 70% → thành công, 9 đạo thiên lôi.
        let r = dk_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        match r {
            DkResult::Success { old_realm, new_realm, strikes, new_level, .. } => {
                assert_eq!(old_realm, "Luyện Khí tầng 9");
                assert_eq!(new_realm, "Trúc Cơ tầng 1");
                assert_eq!(strikes, 9);
                assert_eq!(new_level, 10);
            }
            _ => panic!("phai do kiep thanh cong"),
        }
        let p = st.get("g1", "u1").unwrap();
        assert_eq!(p.realms_unlocked, 2);
        assert_eq!(p.level(), 10);
        assert_eq!(p.realm(), "Trúc Cơ tầng 1");
        assert!(!p.needs_breakthrough());
    }

    #[test]
    fn dk_that_bai_mat_exp_lt_va_cooldown() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let p = st.get_or_create("g1", "u1", "Tester");
        p.exp = 4500;
        p.linh_thach = 1000;
        // roll 0.999 > 70% → thất bại: mất 15% EXP dư (900→135)
        // + 10% Linh Thạch (1000→100), cooldown 5 phút.
        let r = dk_attempt(&mut st, "g1", "u1", "Tester", T0, 0.999);
        match r {
            DkResult::Fail { lost_exp, lost_lt, .. } => {
                assert_eq!(lost_exp, 135);
                assert_eq!(lost_lt, 100);
            }
            _ => panic!("phai do kiep that bai"),
        }
        let p = st.get("g1", "u1").unwrap();
        assert_eq!(p.exp, 4365);
        assert_eq!(p.linh_thach, 900);
        assert_eq!(p.realm(), "Luyện Khí tầng 9");
        // Độ kiếp lại ngay → cooldown.
        let r = dk_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        assert!(matches!(r, DkResult::Cooldown { .. }));
    }

    #[test]
    fn go_ngan_nhan_them_4_tu_khoa_gd2() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Chưa join: 4 từ khóa mới không nhận.
        assert!(!is_tutien_short_message(&st, "g1", "u1", "va"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "tinhtoa"));
        run(&mut st, "g1", "u1", &["join"], T0);
        assert!(st.short_mode("g1", "u1"));
        // Đã join: đủ 4 từ khóa mới nhận, từ lạ vẫn không.
        for kw in ["va", "van", "tinhtoa", "dk"] {
            assert!(is_tutien_short_message(&st, "g1", "u1", kw), "{kw} phai nhan");
            assert_eq!(parse_short_args(&st, "g1", "u1", kw).unwrap(), vec![kw.to_string()]);
        }
        assert!(!is_tutien_short_message(&st, "g1", "u1", "bxh"));
        assert!(!is_tutien_short_message(&st, "g1", "u1", "shop"));
    }

    #[test]
    fn spec_the_va_van_tinhtoa_dk_dung_kind_va_gif() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Thẻ va: kind "va", data đủ trường renderer cần, không có gif.
        let StageResult::Fought(f) = va_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0) else {
            panic!("phai danh duoc")
        };
        let spec = stage_spec(&f, false, true);
        assert_eq!(spec["kind"], "va");
        assert_eq!(spec["data"]["zone"], "Ải 1 — Rừng U Minh");
        assert_eq!(spec["data"]["monster"], "U Minh Lang Vương");
        assert_eq!(spec["data"]["monster_power"], 70);
        assert_eq!(spec["data"]["win"], true);
        assert!(spec.get("gif").is_none());
        // Thẻ van: kind "van", zone ghi quét nhanh, KHÔNG webp/gif.
        let spec = stage_spec(&f, true, true);
        assert_eq!(spec["kind"], "van");
        assert!(spec["data"]["zone"].as_str().unwrap().contains("Quét nhanh"));
        assert!(spec.get("gif").is_none());
        assert!(spec.get("webp").is_none());
        // Thẻ tinhtoa: kind "tinhtoa", data khớp renderer.
        let spec = tinhtoa_spec(3, 180, 60, false, 1, true);
        assert_eq!(spec["kind"], "tinhtoa");
        assert_eq!(spec["data"]["hours"], 3);
        assert_eq!(spec["data"]["exp_gained"], 180);
        assert_eq!(spec["data"]["rate_per_hour"], 60);
        // Thẻ dk thành công: kind "dk" + gif "do-kiep" cho adapter;
        // thất bại: không có gif.
        let ok = dk_spec("Luyện Khí tầng 9", "Trúc Cơ tầng 1", true, 9, 0.7, 0, 0, true);
        assert_eq!(ok["kind"], "dk");
        assert_eq!(ok["gif"], "do-kiep");
        assert_eq!(ok["data"]["new_realm"], "Trúc Cơ tầng 1");
        let fail = dk_spec("Luyện Khí tầng 9", "Luyện Khí tầng 9", false, 5, 0.7, 135, 100, true);
        assert_eq!(fail["kind"], "dk");
        assert!(fail.get("gif").is_none());
        // /tt tinhtoa lần đầu qua handle_command → thẻ tinhtoa thật.
        let out = run(&mut st, "g1", "u2", &["tinhtoa"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "tinhtoa"),
            TuTienReply::None => panic!("tinhtoa phai ra the"),
        }
        // /tt dk khi chưa đủ EXP → thẻ notice, không phải dk.
        let out = run(&mut st, "g1", "u2", &["dk"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "notice"),
            TuTienReply::None => panic!("dk chua du phai ra the bao"),
        }
        // Game TẮT: va/van/tinhtoa/dk im lặng.
        let mut st2 = TuTienState::default();
        for args in [&["va"][..], &["van"][..], &["tinhtoa"][..], &["dk"][..]] {
            let out = run(&mut st2, "g1", "u1", args, T0);
            assert!(matches!(out.reply, TuTienReply::None), "{args:?} phai im khi game TAT");
        }
    }
}
