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
//! - BXH, cp/tui/mac/ban/soi, shop/choden/
//!   trade/pk, boss auto, đại chiến, reset (GĐ4–GĐ5). Trạng thái Boss
//!   tự động / Đại chiến trong menu GĐ1 luôn là TẮT (thật — chưa có
//!   tính năng), không hardcode BẬT.
//! - GĐ3 đã thêm: luyen/an/duc/ch/pet + pb/thap/sanboss/tm + công thức
//!   lực chiến mở rộng (vũ khí/cường hóa/pet). KHÔNG gửi GIF luyen-dan/
//!   boss mẫu w1/w2 (user chê xấu 2026-11-30 ~11:38 — bỏ hẳn, thiết kế
//!   lại sau GĐ5 theo `~/workspace/jt-tt-redesign-refs.md`).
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
pub const TUTIEN_USAGE: &str = "tt [hd|hoso|linhcan|daohieu|diemdanh|va|van|tinhtoa|dk|luyen|an|duc|ch|pet|pb|thap|sanboss|tm|cp|tui|mac|ban|soi|shop|choden|trade|pk|bxh|on|off|join|out]";

/// File lưu bền state Tu Tiên (cùng thư mục `data/` với
/// `data/tlmn_wallet.json`; `.gitignore` đã chặn `data/*`).
pub const TUTIEN_FILE: &str = "data/tutien.json";
/// Biến môi trường đổi đường dẫn file (vd test / chạy nhiều bot).
pub const TUTIEN_FILE_ENV: &str = "TUTIEN_FILE";

/// Từ khóa subcommand GĐ1+GĐ2+GĐ3 nhận ở chế độ gõ ngắn (không prefix).
pub const SHORT_KEYWORDS: &[&str] = &[
    "hd", "hoso", "linhcan", "daohieu", "diemdanh", "on", "off", "va", "van", "tinhtoa", "dk",
    "luyen", "duc", "an", "ch", "pet", "pb", "thap", "sanboss", "tm",
    "cp", "tui", "mac", "ban", "soi", "shop", "choden", "trade", "pk", "bxh",
    "boss",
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
/// Đây là lực chiến KHÔNG tính đồ đạc/pet (GĐ2 giữ nguyên để test cũ
/// + công thức gốc không đổi); lực chiến tổng xem `power_of_total`.
pub fn power_of_full(level: u32, streak: u32, stage: u32) -> i64 {
    power_of(level, streak) + (stage.max(1).saturating_sub(1) as i64) * 20
}

// ── GĐ3: đồ đạc / pet cộng vào lực chiến dùng chung ────────────────────────
//
// Vũ khí (đúc khí): +15/cấp. Cường hóa trang bị: +10/cấp.
// Pet: chưa có pet → +0; pet cấp L → 20 + 10×(L−1) (cấp 1 → +20).
// `Player::power()` = `power_of_full` + `power_of_gear` — mọi lệnh sau
// (va/van/pb/thap/sanboss/pk...) đều dùng lực chiến tổng này.

/// Lực chiến cộng thêm từ vũ khí + cường hóa + pet.
pub fn power_of_gear(weapon_level: u32, enhance_level: u32, pet_level: u32) -> i64 {
    let weapon = weapon_level as i64 * 15;
    let enhance = enhance_level as i64 * 10;
    let pet = if pet_level == 0 {
        0
    } else {
        20 + (pet_level.saturating_sub(1) as i64) * 10
    };
    weapon + enhance + pet
}

/// Lực chiến TỔNG: gốc (cấp + chuỗi + ải) + đồ đạc/pet (GĐ3).
pub fn power_of_total(
    level: u32,
    streak: u32,
    stage: u32,
    weapon_level: u32,
    enhance_level: u32,
    pet_level: u32,
) -> i64 {
    power_of_full(level, streak, stage) + power_of_gear(weapon_level, enhance_level, pet_level)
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

// ── GĐ4: vật phẩm / shop / chợ đen ─────────────────────────────────────────
//
// Kho đồ (`Player::inventory`: mã vật phẩm → số lượng) + vũ khí đang mặc
// (`equipped_weapon`: mã) + đạo lữ (`partner_uid`/`partner_name`) +
// cooldown PK. Giá bán = 1/2 giá mua (làm tròn xuống). Vũ khí đang mặc
// cộng lực chiến +15/cấp theo đúng công thức GĐ3 (`power_of_gear`),
// CỘNG THÊM vào lực chiến rèn (`weapon_level`) — vũ khí rèn là vũ khí
// gốc, vũ khí mua là vũ khí cầm tay.

/// Gộp chữ có dấu về chữ gốc (à/á/â/ã... → a, đ → d), bỏ khoảng trắng /
/// gạch dưới / gạch ngang, viết thường — để `/tt shop mua kiem sat`
/// khớp "Kiếm Sắt" và `/tt soi @Nguyễn Văn A` khớp tên hiển thị.
pub fn fold_query(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_whitespace() || c == '_' || c == '-' {
            continue;
        }
        let base = match c {
            'à' | 'á' | 'â' | 'ã' | 'ả' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ê' | 'ẻ' | 'ẹ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'î' | 'ỉ' | 'ị' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ỏ' | 'ọ' | 'ơ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' => 'o',
            'ù' | 'ú' | 'û' | 'ủ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            other => other,
        };
        for lc in base.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Weapon,
    Pill,
}

/// Định nghĩa 1 vật phẩm trong catalog (shop + chợ đen).
#[derive(Debug, Clone, Copy)]
pub struct ItemDef {
    pub code: &'static str,
    pub name: &'static str,
    pub kind: ItemKind,
    /// Cấp vũ khí (chỉ vũ khí; đan = 0). Lực chiến +15/cấp.
    pub level: u32,
    /// Giá mua (Linh Thạch). Giá bán = giá mua / 2 (làm tròn xuống).
    pub price: i64,
    pub tag: &'static str,
    pub rarity: &'static str,
    pub desc: &'static str,
}

/// Hàng cửa hàng thường (mua bằng `/tt shop mua <mã>`).
pub const SHOP_ITEMS: &[ItemDef] = &[
    ItemDef { code: "kiem_go", name: "Kiếm Gỗ", kind: ItemKind::Weapon, level: 1, price: 100, tag: "Kiếm", rarity: "Thường", desc: "Vũ khí cấp 1 · +15 lực chiến" },
    ItemDef { code: "kiem_sat", name: "Kiếm Sắt", kind: ItemKind::Weapon, level: 3, price: 500, tag: "Kiếm", rarity: "Thượng phẩm", desc: "Vũ khí cấp 3 · +45 lực chiến" },
    ItemDef { code: "kiem_bac", name: "Kiếm Bạc", kind: ItemKind::Weapon, level: 5, price: 1_500, tag: "Kiếm", rarity: "Thượng phẩm", desc: "Vũ khí cấp 5 · +75 lực chiến" },
    ItemDef { code: "kiem_vang", name: "Kiếm Vàng", kind: ItemKind::Weapon, level: 8, price: 4_000, tag: "Kiếm", rarity: "Cực phẩm", desc: "Vũ khí cấp 8 · +120 lực chiến" },
    ItemDef { code: "thuong_long", name: "Thương Long", kind: ItemKind::Weapon, level: 10, price: 8_000, tag: "Thương", rarity: "Cực phẩm", desc: "Vũ khí cấp 10 · +150 lực chiến" },
    ItemDef { code: "dan_tu_khi", name: "Tụ Khí Đan", kind: ItemKind::Pill, level: 0, price: 60, tag: "Đan", rarity: "Thượng phẩm", desc: "Ăn bằng /tt an · +EXP theo cấp" },
];

/// Hàng hiếm chỉ bán ở chợ đen (không bán ở shop thường).
pub const CHODEN_ITEMS: &[ItemDef] = &[
    ItemDef { code: "cung_nguyet", name: "Cung Nguyệt", kind: ItemKind::Weapon, level: 11, price: 12_000, tag: "Cung", rarity: "Cực phẩm", desc: "Vũ khí cấp 11 · +165 lực chiến" },
    ItemDef { code: "kiem_ma", name: "Kiếm Ma", kind: ItemKind::Weapon, level: 12, price: 15_000, tag: "Kiếm", rarity: "Truyền Thuyết", desc: "Vũ khí cấp 12 · +180 lực chiến" },
    ItemDef { code: "dao_huyet", name: "Đao Huyết", kind: ItemKind::Weapon, level: 13, price: 18_000, tag: "Đao", rarity: "Truyền Thuyết", desc: "Vũ khí cấp 13 · +195 lực chiến" },
    ItemDef { code: "phat_tran", name: "Phất Trần Tiên", kind: ItemKind::Weapon, level: 14, price: 20_000, tag: "Phất", rarity: "Truyền Thuyết", desc: "Vũ khí cấp 14 · +210 lực chiến" },
    ItemDef { code: "thuong_thien", name: "Thương Thiên", kind: ItemKind::Weapon, level: 15, price: 25_000, tag: "Thương", rarity: "Truyền Thuyết", desc: "Vũ khí cấp 15 · +225 lực chiến" },
];

/// Tìm vật phẩm theo mã hoặc tên (không phân biệt hoa/thường, dấu,
/// khoảng trắng — "kiem sat", "Kiếm Sắt", "kiemsat" đều khớp).
pub fn find_item(query: &str) -> Option<&'static ItemDef> {
    let q = fold_query(query.trim().trim_start_matches('@'));
    if q.is_empty() {
        return None;
    }
    SHOP_ITEMS
        .iter()
        .chain(CHODEN_ITEMS.iter())
        .find(|d| fold_query(d.code) == q || fold_query(d.name) == q)
}

/// Giá bán lại = 1/2 giá mua, làm tròn xuống.
pub fn sell_price(item: &ItemDef) -> i64 {
    item.price / 2
}

/// Lực chiến cộng thêm khi mặc vũ khí này: +15/cấp (công thức GĐ3).
pub fn weapon_power(item: &ItemDef) -> i64 {
    item.level as i64 * 15
}

/// Hàng chợ đen hôm nay: 3–5 món hiếm, xoay vòng theo ngày (Asia/Saigon)
/// — cùng 1 ngày luôn ra cùng 1 danh sách, ngày sau đổi món.
pub fn choden_items_for_day(day_number: u64) -> Vec<&'static ItemDef> {
    let n = CHODEN_ITEMS.len();
    let count = 3 + (day_number % 3) as usize;
    let start = (day_number % n as u64) as usize;
    (0..count).map(|i| &CHODEN_ITEMS[(start + i) % n]).collect()
}

/// Số ngày (Asia/Saigon) từ epoch — dùng cho vòng xoay chợ đen.
pub fn saigon_day_number(now_ms: u64) -> u64 {
    (now_ms / 1_000 + 7 * 3_600) / 86_400
}

/// Số ô túi đồ tối đa (hiển thị trên thẻ `/tt tui`).
pub const TUI_CAP: u32 = 24;
/// Cooldown PK: 5 phút/lượt thách đấu (chống spam).
pub const PK_COOLDOWN_MS: u64 = 5 * 60 * 1_000;
/// PK thắng: +100 EXP; cướp tối đa 100 Linh Thạch từ người thua.
pub const PK_WIN_EXP: u64 = 100;
pub const PK_WIN_LT: i64 = 100;
/// PK thua: +5 EXP an ủi, không mất đồ.
pub const PK_LOSE_EXP: u64 = 5;

/// Tỉ lệ thắng PK: 50% khi ngang lực chiến, ±1% mỗi 6 lực chiến chênh,
/// kẹp [5%, 95%] — cùng công thức vượt ải (`va_win_chance`).
pub fn pk_win_chance(my_power: i64, foe_power: i64) -> f64 {
    (0.5 + (my_power - foe_power) as f64 / 600.0).clamp(0.05, 0.95)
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

/// Linh thú của 1 người chơi (GĐ3 — `/tt pet` nhận lần đầu, cho ăn lên cấp).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PetState {
    pub name: String,
    pub element: LinhCan,
    pub level: u32,
}

impl Default for PetState {
    fn default() -> Self {
        PetState { name: String::new(), element: LinhCan::Kim, level: 1 }
    }
}

/// Boss chung của 1 nhóm (GĐ3 — `/tt sanboss`): HP chung, ai đánh cũng
/// trừ HP. `respawn_at_ms = 0` = boss đang sống; > 0 = đã bị hạ, boss
/// mới xuất hiện lúc đó. `participants`: uid → tổng sát thương đã gây.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupBoss {
    pub name: String,
    pub hp_max: i64,
    pub hp_now: i64,
    pub spawn_index: u32,
    pub respawn_at_ms: u64,
    pub participants: HashMap<String, i64>,
    pub killer_uid: String,
}

/// Tông môn trong 1 nhóm (GĐ3 — `/tt tm`): lưu theo nhóm, tông chủ là
/// người lập tông. `members`: uid thành viên (gồm tông chủ).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sect {
    pub name: String,
    pub leader_uid: String,
    pub leader_name: String,
    pub level: u32,
    pub members: Vec<String>,
    pub member_names: HashMap<String, String>,
    pub contribution: u64,
}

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
    // ── GĐ3 ──────────────────────────────────────────────────────────
    /// Số viên đan đang có trong hồ sơ (`/tt luyen` luyện ra, `/tt an` ăn).
    pub pills: u32,
    /// Cấp vũ khí (`/tt duc` đúc lên, bắt đầu cấp 0; +15 lực chiến/cấp).
    pub weapon_level: u32,
    /// Cấp cường hóa trang bị (`/tt ch`, bắt đầu cấp 0; +10 lực chiến/cấp).
    pub enhance_level: u32,
    /// Linh thú (`/tt pet`): None = chưa nhận pet.
    pub pet: Option<PetState>,
    /// Số phụ bản đã qua (`/tt pb`): thắng +1, độ khó tăng theo số này.
    pub pb_clears: u32,
    /// Tầng tháp hiện tại (`/tt thap`, 0 = hồ sơ cũ → coi như tầng 1).
    pub tower_floor: u32,
    /// Mốc ms hết cooldown luyện đan (10 phút/lần thử).
    pub luyen_blocked_until_ms: u64,
    /// Mốc ms hết cooldown phụ bản (30 phút/lần thử).
    pub pb_blocked_until_ms: u64,
    /// Mốc ms hết cooldown thua leo tháp (5 phút).
    pub thap_blocked_until_ms: u64,
    /// Mốc ms hết cooldown cường hóa (5 phút/lần thử).
    pub ch_blocked_until_ms: u64,
    /// Tên tông môn của mình trong nhóm này (None = chưa vào tông).
    pub sect: Option<String>,
    // ── GĐ4 ──────────────────────────────────────────────────────────
    /// Kho đồ: mã vật phẩm → số lượng (`/tt tui` / `shop` / `ban` /
    /// `trade`). Vũ khí đang mặc KHÔNG nằm trong kho (đã lấy ra).
    pub inventory: HashMap<String, u32>,
    /// Mã vũ khí đang mặc (None = tay không). Lực chiến +15/cấp.
    pub equipped_weapon: Option<String>,
    /// Đạo lữ (`/tt cp`): uid + tên hiển thị của người kia (None = độc thân).
    pub partner_uid: Option<String>,
    pub partner_name: Option<String>,
    /// Mốc ms hết cooldown PK (5 phút/lượt thách đấu).
    pub pk_blocked_until_ms: u64,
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
            pills: 0,
            weapon_level: 0,
            enhance_level: 0,
            pet: None,
            pb_clears: 0,
            tower_floor: 1,
            luyen_blocked_until_ms: 0,
            pb_blocked_until_ms: 0,
            thap_blocked_until_ms: 0,
            ch_blocked_until_ms: 0,
            sect: None,
            inventory: HashMap::new(),
            equipped_weapon: None,
            partner_uid: None,
            partner_name: None,
            pk_blocked_until_ms: 0,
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
    /// Lực chiến đầy đủ (cấp hiệu dụng + chuỗi + ải đã qua + đồ đạc/pet GĐ3
    /// + vũ khí đang mặc GĐ4).
    pub fn power(&self) -> i64 {
        power_of_total(
            self.level(),
            self.streak,
            self.stage_no(),
            self.weapon_level,
            self.enhance_level,
            self.pet.as_ref().map(|p| p.level).unwrap_or(0),
        ) + self.equipped_power()
    }
    /// Lực chiến cộng thêm từ vũ khí đang mặc: +15/cấp (0 = tay không).
    pub fn equipped_power(&self) -> i64 {
        self.equipped_weapon
            .as_deref()
            .and_then(find_item)
            .map(weapon_power)
            .unwrap_or(0)
    }
    /// Tên vũ khí đang mặc (None = chưa mặc gì).
    pub fn equipped_weapon_name(&self) -> Option<&'static str> {
        self.equipped_weapon.as_deref().and_then(find_item).map(|d| d.name)
    }
    /// Tổng số món trong túi (kể cả đan, chưa kể vũ khí đang mặc).
    pub fn bag_count(&self) -> u32 {
        self.inventory.values().sum::<u32>() + self.pills
    }
    /// Ải hiện tại (hồ sơ cũ stage = 0 → ải 1).
    pub fn stage_no(&self) -> u32 {
        self.stage.max(1)
    }
    /// Tầng tháp hiện tại (hồ sơ cũ tower_floor = 0 → tầng 1).
    pub fn tower_floor_no(&self) -> u32 {
        self.tower_floor.max(1)
    }
    /// Cấp pet (0 = chưa có pet).
    pub fn pet_level(&self) -> u32 {
        self.pet.as_ref().map(|p| p.level).unwrap_or(0)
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

/// Yêu cầu reset đang chờ xác nhận (GĐ5 — `/tt reset`): chỉ người đã
/// gõ `/tt reset` mới được xác nhận, trong cửa sổ
/// `RESET_CONFIRM_WINDOW_MS`, quá hạn phải gõ lại.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ResetPending {
    pub uid: String,
    pub expires_at_ms: u64,
}

/// Toàn bộ state Tu Tiên: key hồ sơ `"group_id:uid"`, cờ bật/tắt
/// theo nhóm (vắng = TẮT — nhóm mới mặc định TẮT như bot OFF).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TuTienState {
    pub players: HashMap<String, Player>,
    pub groups_enabled: HashMap<String, bool>,
    /// Boss chung theo nhóm (GĐ3): key = thread_id.
    pub bosses: HashMap<String, GroupBoss>,
    /// Tông môn theo nhóm (GĐ3): key = `"{thread}:{tên tông lowercase}"`.
    pub sects: HashMap<String, Sect>,
    // ── GĐ5 ──────────────────────────────────────────────────────────
    /// Boss tự động theo nhóm (GĐ5 — `/tt boss on|off`, vắng = TẮT).
    pub boss_auto: HashMap<String, bool>,
    /// Đại chiến Tông Môn tự động theo nhóm (GĐ5 — `/tt tm auto on|off`).
    pub tm_auto: HashMap<String, bool>,
    /// Mốc ms lần boss tự động xuất hiện gần nhất theo nhóm (để giữ
    /// nhịp `BOSS_AUTO_INTERVAL_MS`; 0 = chưa từng spawn tự động).
    pub boss_auto_last_ms: HashMap<String, u64>,
    /// Ngày Saigon ("YYYY-MM-DD", Chủ nhật) đã đánh đại chiến gần nhất
    /// theo nhóm — 1 tuần chỉ đánh 1 trận.
    pub tm_war_last_date: HashMap<String, String>,
    /// Yêu cầu reset đang chờ xác nhận theo nhóm (GĐ5).
    pub reset_pending: HashMap<String, ResetPending>,
}

fn sect_key(thread_id: &str, name: &str) -> String {
    format!("{}:{}", thread_id, name.to_lowercase())
}

impl TuTienState {
    /// Tìm tông theo tên trong nhóm (so tên không phân biệt hoa/thường).
    pub fn find_sect(&self, thread_id: &str, name: &str) -> Option<&Sect> {
        self.sects.get(&sect_key(thread_id, name))
    }

    /// Số boss đã xuất hiện trong nhóm (để xoay tên + tăng HP).
    pub fn boss_spawn_count(&self, thread_id: &str) -> u32 {
        self.bosses.get(thread_id).map(|b| b.spawn_index).unwrap_or(0)
    }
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

    /// Boss tự động có đang bật trong nhóm không (vắng = TẮT).
    pub fn is_boss_auto(&self, thread_id: &str) -> bool {
        self.boss_auto.get(thread_id).copied().unwrap_or(false)
    }

    pub fn set_boss_auto(&mut self, thread_id: &str, enabled: bool) {
        self.boss_auto.insert(thread_id.to_string(), enabled);
    }

    /// Đại chiến Tông Môn tự động có đang bật trong nhóm không (vắng = TẮT).
    pub fn is_tm_auto(&self, thread_id: &str) -> bool {
        self.tm_auto.get(thread_id).copied().unwrap_or(false)
    }

    pub fn set_tm_auto(&mut self, thread_id: &str, enabled: bool) {
        self.tm_auto.insert(thread_id.to_string(), enabled);
    }

    pub fn get(&self, thread_id: &str, uid: &str) -> Option<&Player> {
        self.players.get(&player_key(thread_id, uid))
    }

    pub fn get_mut(&mut self, thread_id: &str, uid: &str) -> Option<&mut Player> {
        self.players.get_mut(&player_key(thread_id, uid))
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
                pills: 0,
                weapon_level: 0,
                enhance_level: 0,
                pet: None,
                pb_clears: 0,
                tower_floor: 1,
                luyen_blocked_until_ms: 0,
                pb_blocked_until_ms: 0,
                thap_blocked_until_ms: 0,
                ch_blocked_until_ms: 0,
                sect: None,
                inventory: HashMap::new(),
                equipped_weapon: None,
                partner_uid: None,
                partner_name: None,
                pk_blocked_until_ms: 0,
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

// ── GĐ3: luyện đan / ăn đan / đúc khí / cường hóa / pet ──────────────────
//
// `roll` (0.0..1.0) truyền từ ngoài như GĐ2 để test quyết định được.

/// Luyện đan: 50 Linh Thạch/lần, cooldown 10 phút/lần thử.
pub const LUYEN_COST: i64 = 50;
pub const LUYEN_COOLDOWN_MS: u64 = 10 * 60 * 1_000;
/// Cường hóa: cooldown 5 phút/lần thử.
pub const CH_COOLDOWN_MS: u64 = 5 * 60 * 1_000;
/// Phụ bản: cooldown 30 phút/lần thử (thắng hay thua đều tốn lượt).
pub const PB_COOLDOWN_MS: u64 = 30 * 60 * 1_000;
/// Leo tháp thua: cooldown 5 phút (thắng leo tiếp ngay được).
pub const THAP_LOSE_COOLDOWN_MS: u64 = 5 * 60 * 1_000;
/// Boss bị hạ: boss mới xuất hiện sau 1 giờ.
pub const BOSS_RESPAWN_MS: u64 = 60 * 60 * 1_000;
/// Lập tông: 1000 Linh Thạch.
pub const TM_CREATE_COST: i64 = 1000;
/// Tông tối đa 50 thành viên.
pub const SECT_MAX_MEMBERS: usize = 50;

/// Tỉ lệ luyện đan thành công theo cấp: 55% + 2%/cấp, kẹp [50%, 90%].
pub fn luyen_success_chance(level: u32) -> f64 {
    (0.55 + level.max(1) as f64 * 0.02).clamp(0.50, 0.90)
}

/// EXP khi ăn 1 viên đan: 100 + 10×cấp hiệu dụng.
pub fn eat_pill_exp(level: u32) -> u64 {
    100 + level.max(1) as u64 * 10
}

/// Giá đúc khí theo cấp vũ khí hiện tại: 100 + 50×cấp.
pub fn duc_cost(weapon_level: u32) -> i64 {
    100 + weapon_level as i64 * 50
}

/// Tỉ lệ đúc khí thành công: 90% − 8%/cấp vũ khí, kẹp [20%, 90%].
pub fn duc_success_chance(weapon_level: u32) -> f64 {
    (0.90 - weapon_level as f64 * 0.08).clamp(0.20, 0.90)
}

/// Giá cường hóa theo cấp hiện tại: 80 + 40×cấp.
pub fn ch_cost(enhance_level: u32) -> i64 {
    80 + enhance_level as i64 * 40
}

/// Tỉ lệ cường hóa thành công: 85% − 7%/cấp, kẹp [20%, 85%].
pub fn ch_success_chance(enhance_level: u32) -> f64 {
    (0.85 - enhance_level as f64 * 0.07).clamp(0.20, 0.85)
}

/// Giá cho pet ăn theo cấp pet hiện tại: 20×cấp.
pub fn pet_feed_cost(pet_level: u32) -> i64 {
    20 * pet_level.max(1) as i64
}

/// Tên pet theo hệ Linh Căn (xoay 3 tên/hệ — `idx` từ roll lúc nhận pet).
pub fn pet_name_for(element: LinhCan, idx: usize) -> &'static str {
    const KIM: [&str; 3] = ["Kim Linh Hổ", "Bạch Kim Lang", "Thiết Giáp Quy"];
    const MOC: [&str; 3] = ["Thanh Mộc Lộc", "Lục Đằng Xà", "Mộc Linh Hồ"];
    const THUY: [&str; 3] = ["Huyền Thủy Ngư", "Băng Tâm Hạc", "Thủy Linh Quy"];
    const HOA: [&str; 3] = ["Tiểu Hỏa Hồ", "Liệt Diễm Sư", "Hỏa Vũ Phượng"];
    const THO: [&str; 3] = ["Hậu Thổ Hùng", "Nham Thạch Quy", "Thổ Linh Thử"];
    let arr = match element {
        LinhCan::Kim => KIM,
        LinhCan::Moc => MOC,
        LinhCan::Thuy => THUY,
        LinhCan::Hoa => HOA,
        LinhCan::Tho => THO,
    };
    arr[idx % 3]
}

/// Kỹ năng pet theo hệ Linh Căn.
pub fn pet_skill_for(element: LinhCan) -> &'static str {
    match element {
        LinhCan::Kim => "Kim Cương Trảo — xé rách phòng ngự",
        LinhCan::Moc => "Hồi Xuân Thuật — hồi phục linh lực",
        LinhCan::Thuy => "Huyền Băng Chưởng — đóng băng kẻ địch",
        LinhCan::Hoa => "Hỏa Cầu Thuật — gây sát thương lửa lớn",
        LinhCan::Tho => "Nham Thạch Giáp — tăng phòng ngự",
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LuyenResult {
    Success { pills: u32, cost: i64, chance: f64 },
    Fail { cost: i64, chance: f64 },
    NotEnough { need: i64, have: i64 },
    Cooldown { remaining_ms: u64 },
}

/// Luyện đan: tốn 50 Linh Thạch + cooldown 10 phút/lần thử. Thành công
/// → +1 viên đan trong hồ sơ; thất bại → mất Linh Thạch, không được đan.
pub fn luyen_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> LuyenResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.luyen_blocked_until_ms {
        return LuyenResult::Cooldown { remaining_ms: p.luyen_blocked_until_ms - now_ms };
    }
    if p.linh_thach < LUYEN_COST {
        return LuyenResult::NotEnough { need: LUYEN_COST, have: p.linh_thach };
    }
    let chance = luyen_success_chance(p.level());
    p.linh_thach -= LUYEN_COST;
    p.luyen_blocked_until_ms = now_ms + LUYEN_COOLDOWN_MS;
    if roll < chance {
        p.pills += 1;
        LuyenResult::Success { pills: p.pills, cost: LUYEN_COST, chance }
    } else {
        LuyenResult::Fail { cost: LUYEN_COST, chance }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EatPillResult {
    Ate { exp: u64, pills_left: u32, leveled_up: bool, new_level: u32 },
    NoPills,
}

/// Ăn đan: ăn 1 viên trong hồ sơ → +EXP ngay (100 + 10×cấp).
/// Hết đan → `NoPills` (thẻ báo + gợi ý `/tt luyen`).
pub fn eat_pill(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
) -> EatPillResult {
    let p = state.get_or_create(thread_id, uid, name);
    if p.pills == 0 {
        return EatPillResult::NoPills;
    }
    let old_level = p.level();
    let exp = eat_pill_exp(old_level);
    p.pills -= 1;
    p.exp += exp;
    let new_level = p.level();
    EatPillResult::Ate {
        exp,
        pills_left: p.pills,
        leveled_up: new_level > old_level,
        new_level,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DucResult {
    Success { old_level: u32, new_level: u32, cost: i64, chance: f64, power: i64 },
    Fail { level: u32, cost: i64, chance: f64 },
    NotEnough { need: i64, have: i64 },
}

/// Đúc khí: tốn Linh Thạch (100 + 50×cấp vũ khí), tỉ lệ giảm dần theo
/// cấp. Thành công → vũ khí +1 cấp (+15 lực chiến/cấp); thất bại →
/// mất Linh Thạch, cấp vũ khí giữ nguyên.
pub fn duc_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    roll: f64,
) -> DucResult {
    let p = state.get_or_create(thread_id, uid, name);
    let level = p.weapon_level;
    let cost = duc_cost(level);
    if p.linh_thach < cost {
        return DucResult::NotEnough { need: cost, have: p.linh_thach };
    }
    let chance = duc_success_chance(level);
    p.linh_thach -= cost;
    if roll < chance {
        p.weapon_level += 1;
        DucResult::Success { old_level: level, new_level: p.weapon_level, cost, chance, power: p.power() }
    } else {
        DucResult::Fail { level, cost, chance }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChResult {
    Success { old_level: u32, new_level: u32, cost: i64, chance: f64, power: i64 },
    Fail { old_level: u32, new_level: u32, dropped: bool, cost: i64, chance: f64 },
    NotEnough { need: i64, have: i64 },
    Cooldown { remaining_ms: u64 },
}

/// Cường hóa: tốn Linh Thạch (80 + 40×cấp), tỉ lệ giảm dần theo cấp,
/// cooldown 5 phút/lần thử. Thành công → +1 cấp (+10 lực chiến/cấp);
/// thất bại → từ cấp 3 trở lên RỚT 1 cấp, dưới cấp 3 giữ nguyên cấp.
pub fn ch_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> ChResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.ch_blocked_until_ms {
        return ChResult::Cooldown { remaining_ms: p.ch_blocked_until_ms - now_ms };
    }
    let level = p.enhance_level;
    let cost = ch_cost(level);
    if p.linh_thach < cost {
        return ChResult::NotEnough { need: cost, have: p.linh_thach };
    }
    let chance = ch_success_chance(level);
    p.linh_thach -= cost;
    p.ch_blocked_until_ms = now_ms + CH_COOLDOWN_MS;
    if roll < chance {
        p.enhance_level += 1;
        ChResult::Success { old_level: level, new_level: p.enhance_level, cost, chance, power: p.power() }
    } else {
        let dropped = level >= 3;
        if dropped {
            p.enhance_level -= 1;
        }
        ChResult::Fail { old_level: level, new_level: p.enhance_level, dropped, cost, chance }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PetResult {
    Adopted { name: String, element: LinhCan, level: u32 },
    Fed { name: String, level: u32, cost: i64, power: i64 },
    NotEnough { need: i64, have: i64 },
}

/// Nuôi pet: lần đầu → nhận pet ngẫu nhiên theo Linh Căn (tên + hệ,
/// cấp 1, +20 lực chiến); các lần sau → cho pet ăn bằng Linh Thạch
/// (20×cấp pet) để pet lên cấp (+10 lực chiến/cấp sau).
pub fn pet_action(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    roll: f64,
) -> PetResult {
    let p = state.get_or_create(thread_id, uid, name);
    if p.pet.is_none() {
        let element = p.linh_can;
        let idx = (roll.clamp(0.0, 0.999) * 3.0) as usize;
        let pet_name = pet_name_for(element, idx).to_string();
        p.pet = Some(PetState { name: pet_name.clone(), element, level: 1 });
        return PetResult::Adopted { name: pet_name, element, level: 1 };
    }
    let level = p.pet.as_ref().unwrap().level;
    let cost = pet_feed_cost(level);
    if p.linh_thach < cost {
        return PetResult::NotEnough { need: cost, have: p.linh_thach };
    }
    p.linh_thach -= cost;
    let pet = p.pet.as_mut().unwrap();
    pet.level += 1;
    let fed = PetResult::Fed { name: pet.name.clone(), level: pet.level, cost, power: p.power() };
    fed
}

// ── GĐ3: phụ bản / Vạn Ma Tháp ─────────────────────────────────────────────

/// Độ khó phụ bản theo số lần đã qua: 100 + 60×số lần.
pub fn pb_difficulty(clears: u32) -> i64 {
    100 + clears as i64 * 60
}

/// Tỉ lệ thắng phụ bản: 50% khi ngang lực chiến, ±1% mỗi 6 lực chiến
/// chênh, kẹp [5%, 95%] (cùng công thức vượt ải).
pub fn pb_win_chance(power: i64, clears: u32) -> f64 {
    let diff = power - pb_difficulty(clears);
    (0.5 + diff as f64 / 600.0).clamp(0.05, 0.95)
}

/// Thưởng thắng phụ bản lần thứ `clears` (đã qua): EXP 80 + 20×, LT 50 + 15×.
pub fn pb_reward(clears: u32) -> (u64, i64) {
    let n = clears as u64;
    (80 + n * 20, 50 + n as i64 * 15)
}

/// Độ khó tầng tháp N: 80 + 50×(N−1) (tầng 1 = 80).
pub fn thap_difficulty(floor: u32) -> i64 {
    80 + (floor.max(1).saturating_sub(1) as i64) * 50
}

/// Tỉ lệ thắng leo tháp (cùng công thức vượt ải).
pub fn thap_win_chance(power: i64, floor: u32) -> f64 {
    let diff = power - thap_difficulty(floor);
    (0.5 + diff as f64 / 600.0).clamp(0.05, 0.95)
}

/// Thưởng thắng tầng N: EXP 60 + 10×N, Linh Thạch 40 + 10×N.
pub fn thap_reward(floor: u32) -> (u64, i64) {
    let n = floor.max(1) as u64;
    (60 + n * 10, 40 + n as i64 * 10)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbFight {
    pub win: bool,
    pub clears_fought: u32,
    pub new_clears: u32,
    pub chance: f64,
    pub exp: u64,
    pub lt: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PbResult {
    Fought(PbFight),
    Cooldown { remaining_ms: u64 },
}

/// Phụ bản: vào theo lực chiến, độ khó tăng theo số lần đã qua.
/// Thắng → +1 lần qua, +EXP + Linh Thạch; thua → +5 EXP an ủi.
/// Cooldown 30 phút/lần thử (thắng hay thua đều tốn lượt).
pub fn pb_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> PbResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.pb_blocked_until_ms {
        return PbResult::Cooldown { remaining_ms: p.pb_blocked_until_ms - now_ms };
    }
    let clears = p.pb_clears;
    let power = p.power();
    let chance = pb_win_chance(power, clears);
    let win = roll < chance;
    p.pb_blocked_until_ms = now_ms + PB_COOLDOWN_MS;
    if win {
        let (exp, lt) = pb_reward(clears);
        p.exp += exp;
        p.linh_thach += lt;
        p.pb_clears = clears + 1;
        PbResult::Fought(PbFight {
            win: true,
            clears_fought: clears,
            new_clears: clears + 1,
            chance,
            exp,
            lt,
        })
    } else {
        p.exp += VA_CONSOLATION_EXP;
        PbResult::Fought(PbFight {
            win: false,
            clears_fought: clears,
            new_clears: clears,
            chance,
            exp: VA_CONSOLATION_EXP,
            lt: 0,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThapFight {
    pub win: bool,
    pub floor_fought: u32,
    pub new_floor: u32,
    pub chance: f64,
    pub exp: u64,
    pub lt: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThapResult {
    Fought(ThapFight),
    Cooldown { remaining_ms: u64 },
}

/// Vạn Ma Tháp: leo từng tầng (lưu tầng hiện tại trong hồ sơ).
/// Thắng tầng hiện tại → lên tầng, thưởng tăng theo tầng; thua → ở
/// lại tầng, +5 EXP an ủi, cooldown 5 phút. Thắng leo tiếp ngay được.
pub fn thap_attempt(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> ThapResult {
    let p = state.get_or_create(thread_id, uid, name);
    if now_ms < p.thap_blocked_until_ms {
        return ThapResult::Cooldown { remaining_ms: p.thap_blocked_until_ms - now_ms };
    }
    let floor = p.tower_floor_no();
    let power = p.power();
    let chance = thap_win_chance(power, floor);
    let win = roll < chance;
    if win {
        let (exp, lt) = thap_reward(floor);
        p.exp += exp;
        p.linh_thach += lt;
        p.tower_floor = floor + 1;
        ThapResult::Fought(ThapFight {
            win: true,
            floor_fought: floor,
            new_floor: floor + 1,
            chance,
            exp,
            lt,
        })
    } else {
        p.exp += VA_CONSOLATION_EXP;
        p.thap_blocked_until_ms = now_ms + THAP_LOSE_COOLDOWN_MS;
        ThapResult::Fought(ThapFight {
            win: false,
            floor_fought: floor,
            new_floor: floor,
            chance,
            exp: VA_CONSOLATION_EXP,
            lt: 0,
        })
    }
}

// ── GĐ3: săn boss theo nhóm ────────────────────────────────────────────────

/// Tên boss xoay vòng theo số thứ tự boss đã xuất hiện trong nhóm.
pub fn boss_name_for(spawn_index: u32) -> &'static str {
    const NAMES: [&str; 6] = [
        "Cửu Vĩ Thiên Hồ",
        "Huyết Ma Lão Tổ",
        "U Minh Quỷ Vương",
        "Lôi Kiếp Thiên Thú",
        "Vạn Kiếm Ma Tôn",
        "Hắc Phong Yêu Hoàng",
    ];
    NAMES[((spawn_index.max(1) - 1) % 6) as usize]
}

/// HP tối đa của boss thứ `spawn_index` trong nhóm: 1500 + 500×(số boss
/// trước đó) — boss sau trâu hơn boss trước.
pub fn boss_max_hp(spawn_index: u32) -> i64 {
    1500 + 500 * (spawn_index.max(1).saturating_sub(1) as i64)
}

/// Sát thương 1 đòn theo lực chiến: lực chiến ×(0.8–1.2 theo roll) + 20,
/// tối thiểu 10. Thưởng theo sát thương: EXP = dmg/20, LT = dmg/10.
pub fn boss_damage(power: i64, roll: f64) -> i64 {
    let dmg = (power.max(0) as f64 * (0.8 + roll.clamp(0.0, 1.0) * 0.4)) as i64 + 20;
    dmg.max(10)
}

/// Thưởng người kết liễu boss: +300 EXP + 500 Linh Thạch.
pub const BOSS_KILL_EXP: u64 = 300;
pub const BOSS_KILL_LT: i64 = 500;
/// Thưởng mỗi người tham gia khác khi boss bị hạ: +50 EXP + 100 Linh Thạch.
pub const BOSS_PARTICIPANT_EXP: u64 = 50;
pub const BOSS_PARTICIPANT_LT: i64 = 100;

fn spawn_boss(state: &mut TuTienState, thread_id: &str) {
    let idx = state.bosses.get(thread_id).map(|b| b.spawn_index).unwrap_or(0) + 1;
    let name = boss_name_for(idx);
    let hp_max = boss_max_hp(idx);
    state.bosses.insert(
        thread_id.to_string(),
        GroupBoss {
            name: name.to_string(),
            hp_max,
            hp_now: hp_max,
            spawn_index: idx,
            respawn_at_ms: 0,
            participants: HashMap::new(),
            killer_uid: String::new(),
        },
    );
}

#[derive(Debug, Clone, PartialEq)]
pub struct BossHit {
    /// true khi boss mới xuất hiện trong lượt này (gửi kèm GIF boss).
    pub spawned: bool,
    pub boss_name: String,
    /// Số thứ tự boss trong nhóm (để xoay tên/vùng).
    pub spawn_index: u32,
    pub damage: i64,
    pub hp_now: i64,
    pub hp_max: i64,
    pub exp: u64,
    pub lt: i64,
    pub killed: bool,
    pub killer_reward: bool,
    pub participants_rewarded: u32,
    pub leveled_up: bool,
    pub new_level: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BossResult {
    Hit(BossHit),
    Waiting { remaining_ms: u64 },
}

/// Săn boss: boss chung cả nhóm, HP chung — ai đánh cũng trừ HP.
/// Chưa có boss / boss cũ đã bị hạ quá 1 giờ → boss mới xuất hiện
/// (lượt này đánh luôn). Boss vừa bị hạ chưa tới giờ hồi sinh → chờ.
/// Hạ boss → người kết liễu +300 EXP +500 LT, mỗi người tham gia
/// khác +50 EXP +100 LT; boss mới xuất hiện sau 1 giờ.
pub fn boss_attack(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    now_ms: u64,
    roll: f64,
) -> BossResult {
    // Boss đã chết mà chưa tới giờ hồi sinh → chờ, không đánh được.
    if let Some(b) = state.bosses.get(thread_id) {
        if b.respawn_at_ms > 0 && now_ms < b.respawn_at_ms {
            return BossResult::Waiting { remaining_ms: b.respawn_at_ms - now_ms };
        }
    }
    let spawned = state.bosses.get(thread_id).map(|b| b.respawn_at_ms > 0).unwrap_or(true);
    if spawned {
        spawn_boss(state, thread_id);
    }
    let p = state.get_or_create(thread_id, uid, name);
    let power = p.power();
    let old_level = p.level();
    let damage = boss_damage(power, roll);
    // Ghi sát thương vào boss + cộng thưởng theo sát thương cho người đánh.
    let (boss_name, spawn_index, hp_now, hp_max, killed) = {
        let b = state.bosses.get_mut(thread_id).expect("vừa spawn phải có boss");
        *b.participants.entry(uid.to_string()).or_insert(0) += damage;
        b.hp_now -= damage;
        let killed = b.hp_now <= 0;
        if killed {
            b.hp_now = 0;
            b.respawn_at_ms = now_ms + BOSS_RESPAWN_MS;
            b.killer_uid = uid.to_string();
        }
        (b.name.clone(), b.spawn_index, b.hp_now, b.hp_max, killed)
    };
    let hit_exp = (damage / 20).max(0) as u64;
    let hit_lt = (damage / 10).max(0);
    let mut exp_gain = hit_exp;
    let mut lt_gain = hit_lt;
    let mut participants_rewarded = 0u32;
    if killed {
        // Người kết liễu nhận thêm thưởng lớn; người tham gia khác
        // (đã gây sát thương trước đó) nhận thưởng nhỏ.
        exp_gain += BOSS_KILL_EXP;
        lt_gain += BOSS_KILL_LT;
        let others: Vec<String> = {
            let b = state.bosses.get(thread_id).expect("boss vừa hạ vẫn còn");
            b.participants.keys().filter(|k| k.as_str() != uid).cloned().collect()
        };
        for other in others {
            if let Some(op) = state.players.get_mut(&player_key(thread_id, &other)) {
                op.exp += BOSS_PARTICIPANT_EXP;
                op.linh_thach += BOSS_PARTICIPANT_LT;
                participants_rewarded += 1;
            }
        }
    }
    let p = state.get_or_create(thread_id, uid, name);
    p.exp += exp_gain;
    p.linh_thach += lt_gain;
    let new_level = p.level();
    BossResult::Hit(BossHit {
        spawned,
        boss_name,
        spawn_index,
        damage,
        hp_now,
        hp_max,
        exp: exp_gain,
        lt: lt_gain,
        killed,
        killer_reward: killed,
        participants_rewarded,
        leveled_up: new_level > old_level,
        new_level,
    })
}

// ── GĐ5: boss tự động + đại chiến tông môn tự động + reset ────────────────
//
// Cơ chế hẹn giờ: bot KHÔNG có scheduler riêng — `listen.rs` dùng
// `tokio::time::interval(60s)` (`autosend_tick`) trong vòng select
// chính; mỗi tick spawn task nền gọi `router.run_autosend_tick()`.
// GĐ5 dùng CÙNG cơ chế đó (`router.run_tutien_tick()`, cùng tick 60s,
// `tutien_tick_lock` chống chồng) — không chế scheduler mới.
// Mọi hàm dưới đây đều thuần (không I/O): tick thu thập event rồi
// router vẽ thẻ + gửi; test được bằng `now_ms` cố định.

/// Nhịp boss tự động: boss mới xuất hiện tối đa 6 giờ/lần/nhóm.
pub const BOSS_AUTO_INTERVAL_MS: u64 = 6 * 60 * 60 * 1_000;
/// Đại chiến Tông Môn tự động: Chủ nhật 20:00 giờ Sài Gòn.
pub const TM_WAR_WEEKDAY_SUNDAY: u32 = 0;
pub const TM_WAR_HOUR_SAIGON: u32 = 20;
/// Tick 60s nên cửa sổ "đã tới giờ" rộng 5 phút đầu giờ (tick đầu
/// tiên trong cửa sổ nổ trận; `tm_war_last_date` chặn nổ lần 2).
pub const TM_WAR_WINDOW_MIN: u32 = 5;
/// Thưởng đại chiến: mỗi thành viên tông thắng +200 EXP +300 LT,
/// tông thua +50 EXP +100 LT.
pub const TM_WAR_EXP_WIN: u64 = 200;
pub const TM_WAR_LT_WIN: i64 = 300;
pub const TM_WAR_EXP_LOSE: u64 = 50;
pub const TM_WAR_LT_LOSE: i64 = 100;
/// Cửa sổ xác nhận reset: gõ `/tt reset xacnhan` trong 5 phút.
pub const RESET_CONFIRM_WINDOW_MS: u64 = 5 * 60 * 1_000;

/// (thứ trong tuần, giờ, phút) theo giờ Sài Gòn (UTC+7) từ ms epoch.
/// Thứ: 0 = Chủ nhật … 6 = Thứ bảy (epoch 1970-01-01 là Thứ 5).
pub fn saigon_parts(now_ms: u64) -> (u32, u32, u32) {
    let secs = (now_ms / 1000) as i64 + 7 * 3600;
    let days = secs.div_euclid(86_400);
    let weekday = (days + 4).rem_euclid(7) as u32;
    let tod = secs.rem_euclid(86_400);
    (weekday, (tod / 3600) as u32, ((tod % 3600) / 60) as u32)
}

/// Đã tới giờ đại chiến chưa: Chủ nhật 20:00–20:05 giờ Sài Gòn và
/// tuần này (ngày Chủ nhật này) chưa đánh.
pub fn tm_war_due(now_ms: u64, last_war_date: Option<&str>) -> bool {
    let (weekday, hour, minute) = saigon_parts(now_ms);
    if weekday != TM_WAR_WEEKDAY_SUNDAY || hour != TM_WAR_HOUR_SAIGON || minute >= TM_WAR_WINDOW_MIN
    {
        return false;
    }
    last_war_date.map(|d| d != saigon_date(now_ms)).unwrap_or(true)
}

/// Tổng lực chiến của 1 tông (cộng lực chiến mọi thành viên còn hồ sơ).
pub fn sect_power(state: &TuTienState, thread_id: &str, sect: &Sect) -> i64 {
    sect.members.iter().filter_map(|uid| state.get(thread_id, uid)).map(|p| p.power()).sum()
}

/// Boss tự động vừa xuất hiện (để tick gửi thẻ thông báo).
#[derive(Debug, Clone, PartialEq)]
pub struct BossAutoSpawn {
    pub name: String,
    pub spawn_index: u32,
    pub hp_max: i64,
}

/// Spawn boss tự động khi tới lịch: game BẬT + boss auto BẬT + không
/// có boss đang sống + không trong giờ chờ hồi sinh + đã đủ 6 giờ kể
/// từ lần spawn tự động trước. Dùng chung `spawn_boss` GĐ3 nên tên/HP
/// (1500 + 500×) và thưởng kết liễu (+300 EXP +500 LT) y hệt boss tay.
pub fn boss_auto_spawn(state: &mut TuTienState, thread_id: &str, now_ms: u64) -> Option<BossAutoSpawn> {
    if !state.is_enabled(thread_id) || !state.is_boss_auto(thread_id) {
        return None;
    }
    if let Some(b) = state.bosses.get(thread_id) {
        // Boss đang sống (respawn_at_ms = 0) → không spawn chồng.
        if b.respawn_at_ms == 0 {
            return None;
        }
        // Boss vừa bị hạ, chưa tới giờ hồi sinh → chờ.
        if now_ms < b.respawn_at_ms {
            return None;
        }
    }
    let last = state.boss_auto_last_ms.get(thread_id).copied().unwrap_or(0);
    if now_ms < last.saturating_add(BOSS_AUTO_INTERVAL_MS) {
        return None;
    }
    spawn_boss(state, thread_id);
    state.boss_auto_last_ms.insert(thread_id.to_string(), now_ms);
    let b = state.bosses.get(thread_id)?;
    Some(BossAutoSpawn { name: b.name.clone(), spawn_index: b.spawn_index, hp_max: b.hp_max })
}

/// Kết quả 1 trận đại chiến Tông Môn tự động.
#[derive(Debug, Clone, PartialEq)]
pub struct TmWarResult {
    pub sect_a: String,
    pub sect_b: String,
    pub score_a: i64,
    pub score_b: i64,
    pub winner: String,
    pub winners_rewarded: u32,
    pub losers_rewarded: u32,
}

/// Đại chiến Tông Môn tự động: tới Chủ nhật 20:00 giờ Sài Gòn, 2 tông
/// mạnh nhất nhóm (tổng lực chiến thành viên) đối đầu; điểm = tổng
/// lực chiến, cao hơn thắng (hòa điểm → đông thành viên hơn thắng →
/// tên trước thắng, để kết quả ổn định). Thưởng mọi thành viên 2 tông:
/// thắng +200 EXP +300 LT, thua +50 EXP +100 LT. 1 tuần chỉ 1 trận.
pub fn tm_war_fight(state: &mut TuTienState, thread_id: &str, now_ms: u64) -> Option<TmWarResult> {
    if !state.is_enabled(thread_id) || !state.is_tm_auto(thread_id) {
        return None;
    }
    let today = saigon_date(now_ms);
    if !tm_war_due(now_ms, state.tm_war_last_date.get(thread_id).map(|s| s.as_str())) {
        return None;
    }
    let prefix = format!("{thread_id}:");
    let mut sects: Vec<(String, i64, usize)> = state
        .sects
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, s)| (s.name.clone(), sect_power(state, thread_id, s), s.members.len()))
        .collect();
    if sects.len() < 2 {
        return None;
    }
    sects.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
    let (sect_a, score_a, _) = sects[0].clone();
    let (sect_b, score_b, _) = sects[1].clone();
    let winner = sect_a.clone();
    let mut winners_rewarded = 0u32;
    let mut losers_rewarded = 0u32;
    for (name, is_winner) in [(&sect_a, true), (&sect_b, false)] {
        let Some(sect) = state.find_sect(thread_id, name).cloned() else {
            continue;
        };
        for uid in &sect.members {
            let Some(p) = state.get_mut(thread_id, uid) else {
                continue;
            };
            if is_winner {
                p.exp += TM_WAR_EXP_WIN;
                p.linh_thach += TM_WAR_LT_WIN;
                winners_rewarded += 1;
            } else {
                p.exp += TM_WAR_EXP_LOSE;
                p.linh_thach += TM_WAR_LT_LOSE;
                losers_rewarded += 1;
            }
        }
    }
    state.tm_war_last_date.insert(thread_id.to_string(), today);
    Some(TmWarResult {
        sect_a,
        sect_b,
        score_a,
        score_b,
        winner,
        winners_rewarded,
        losers_rewarded,
    })
}

/// 1 sự kiện tick GĐ5: thẻ Canvas gửi về 1 nhóm.
#[derive(Debug, Clone)]
pub struct TuTienTickEvent {
    pub thread_id: String,
    pub spec: serde_json::Value,
}

/// Quét mọi nhóm đang bật game: boss tự động tới lịch → spawn + thẻ
/// `boss_spawn`; đại chiến tới giờ → đánh + thẻ `daichien`. Trả
/// (events, changed) để store ghi file khi state đổi.
pub fn tutien_tick(state: &mut TuTienState, now_ms: u64) -> (Vec<TuTienTickEvent>, bool) {
    let mut events = Vec::new();
    let mut changed = false;
    let groups: Vec<String> =
        state.groups_enabled.iter().filter(|(_, on)| **on).map(|(g, _)| g.clone()).collect();
    for g in groups {
        if let Some(spawn) = boss_auto_spawn(state, &g, now_ms) {
            changed = true;
            events.push(TuTienTickEvent { thread_id: g.clone(), spec: boss_auto_spec(&spawn, true) });
        }
        if let Some(war) = tm_war_fight(state, &g, now_ms) {
            changed = true;
            events.push(TuTienTickEvent { thread_id: g.clone(), spec: tm_war_spec(&war, true) });
        }
    }
    (events, changed)
}

/// Xóa TOÀN BỘ dữ liệu Tu Tiên của 1 nhóm (reset GĐ5): hồ sơ người
/// chơi, boss, tông môn, cờ boss/tm auto, mốc spawn/war, yêu cầu reset
/// đang chờ. KHÔNG đụng nhóm khác, KHÔNG đụng dữ liệu ngoài game
/// (rank, topchat, config…) và KHÔNG đổi cờ bật/tắt game của nhóm.
/// Trả số hồ sơ người chơi đã xóa.
pub fn wipe_group(state: &mut TuTienState, thread_id: &str) -> usize {
    let prefix = format!("{thread_id}:");
    let before = state.players.len();
    state.players.retain(|k, _| !k.starts_with(&prefix));
    let removed = before - state.players.len();
    state.bosses.remove(thread_id);
    state.sects.retain(|k, _| !k.starts_with(&prefix));
    state.boss_auto.remove(thread_id);
    state.tm_auto.remove(thread_id);
    state.boss_auto_last_ms.remove(thread_id);
    state.tm_war_last_date.remove(thread_id);
    state.reset_pending.remove(thread_id);
    removed
}

// ── GĐ3: tông môn ──────────────────────────────────────────────────────────

/// Chuẩn hóa tên tông: gọn khoảng trắng, 1–20 ký tự, chỉ chữ/số/khoảng trắng.
pub fn sect_name_valid(raw: &str) -> Option<String> {
    let cleaned: String = raw.trim().split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || cleaned.chars().count() > 20 {
        return None;
    }
    if !cleaned.chars().all(|c| c.is_alphanumeric() || c == ' ') {
        return None;
    }
    Some(cleaned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectCreateResult {
    Created,
    AlreadyInSect,
    NameTaken,
    NameInvalid,
    NotEnough { need: i64, have: i64 },
}

/// Lập tông mới: tốn 1000 Linh Thạch, chỉ khi chưa có tông; tên tông
/// duy nhất trong nhóm. Người lập làm tông chủ.
pub fn tm_create(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    raw: &str,
) -> SectCreateResult {
    let Some(sect_name) = sect_name_valid(raw) else {
        return SectCreateResult::NameInvalid;
    };
    if state.find_sect(thread_id, &sect_name).is_some() {
        return SectCreateResult::NameTaken;
    }
    let p = state.get_or_create(thread_id, uid, name);
    if p.sect.is_some() {
        return SectCreateResult::AlreadyInSect;
    }
    if p.linh_thach < TM_CREATE_COST {
        return SectCreateResult::NotEnough { need: TM_CREATE_COST, have: p.linh_thach };
    }
    p.linh_thach -= TM_CREATE_COST;
    let display_name = crate::clean_name(name, "Đạo hữu");
    let mut members = Vec::new();
    members.push(uid.to_string());
    let mut member_names = HashMap::new();
    member_names.insert(uid.to_string(), display_name.clone());
    state.sects.insert(
        sect_key(thread_id, &sect_name),
        Sect {
            name: sect_name.clone(),
            leader_uid: uid.to_string(),
            leader_name: display_name,
            level: 1,
            members,
            member_names,
            contribution: 0,
        },
    );
    state.get_or_create(thread_id, uid, name).sect = Some(sect_name);
    SectCreateResult::Created
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectJoinResult {
    Joined,
    AlreadyInSect,
    NotFound,
    Full,
}

/// Xin vào tông có sẵn trong nhóm (tìm theo tên, không phân biệt hoa/thường).
pub fn tm_join(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    raw: &str,
) -> SectJoinResult {
    let p = state.get_or_create(thread_id, uid, name);
    if p.sect.is_some() {
        return SectJoinResult::AlreadyInSect;
    }
    let cleaned: String = raw.trim().split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(sect) = state.sects.get_mut(&sect_key(thread_id, &cleaned)) else {
        return SectJoinResult::NotFound;
    };
    if sect.members.len() >= SECT_MAX_MEMBERS {
        return SectJoinResult::Full;
    }
    let sect_name = sect.name.clone();
    sect.members.push(uid.to_string());
    sect.member_names.insert(uid.to_string(), crate::clean_name(name, "Đạo hữu"));
    state.get_or_create(thread_id, uid, name).sect = Some(sect_name);
    SectJoinResult::Joined
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectOutResult {
    Left,
    Disbanded,
    NoSect,
}

/// Rời tông: thành viên thường chỉ rời khỏi tông; tông chủ rời →
/// tông GIẢI TÁN (mọi thành viên mất tông).
pub fn tm_out(state: &mut TuTienState, thread_id: &str, uid: &str) -> SectOutResult {
    let Some(p) = state.get(thread_id, uid) else {
        return SectOutResult::NoSect;
    };
    let Some(sect_name) = p.sect.clone() else {
        return SectOutResult::NoSect;
    };
    let key = sect_key(thread_id, &sect_name);
    let Some(sect) = state.sects.get(&key) else {
        // Tông không còn trong map (đã giải tán trước đó) → dọn field.
        if let Some(pm) = state.players.get_mut(&player_key(thread_id, uid)) {
            pm.sect = None;
        }
        return SectOutResult::NoSect;
    };
    if sect.leader_uid == uid {
        // Tông chủ rời → giải tán: xóa tông + dọn field tông mọi thành viên.
        state.sects.remove(&key);
        let prefix = format!("{thread_id}:");
        for (k, pm) in state.players.iter_mut() {
            if k.starts_with(&prefix) && pm.sect.as_deref() == Some(sect_name.as_str()) {
                pm.sect = None;
            }
        }
        SectOutResult::Disbanded
    } else {
        if let Some(sect) = state.sects.get_mut(&key) {
            sect.members.retain(|m| m != uid);
            sect.member_names.remove(uid);
        }
        if let Some(pm) = state.players.get_mut(&player_key(thread_id, uid)) {
            pm.sect = None;
        }
        SectOutResult::Left
    }
}

// ── Store bền qua restart (file JSON, mẫu MemTlmnWallet) ───────────────────

// ── GĐ4: đạo lữ / túi đồ / shop / chợ đen / trade / PK / BXH ─────────────
//
// Cách tìm người chơi khác: router/adapter KHÔNG truyền mentions vào
// `TuTienInput` (chỉ có args text), nên đích `@Tên` được khớp theo tên
// hiển thị đã lưu trong hồ sơ (không dấu/hoa-thường/khoảng trắng), hoặc
// theo uid số thẳng (`/tt soi 418669971689260834`). Không khớp → thẻ
// báo không tìm thấy, không tự tạo hồ sơ cho người khác.

/// Tìm người chơi trong nhóm theo tên hiển thị hoặc uid số.
/// Trả (uid, tên hiển thị đã lưu). Không tạo hồ sơ mới.
pub fn resolve_target(
    state: &TuTienState,
    thread_id: &str,
    raw: &str,
) -> Option<(String, String)> {
    let q = raw.trim().trim_start_matches('@').trim();
    if q.is_empty() {
        return None;
    }
    if q.chars().all(|c| c.is_ascii_digit()) {
        return state
            .get(thread_id, q)
            .map(|p| (p.uid.clone(), p.name.clone()));
    }
    let folded = fold_query(q);
    let prefix = format!("{thread_id}:");
    state
        .players
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .find(|(_, p)| fold_query(&p.name) == folded)
        .map(|(_, p)| (p.uid.clone(), p.name.clone()))
}

/// Tách (mã/tên vật phẩm, số lượng) khỏi đuôi args: số cuối (nếu có)
///
/// là số lượng, còn lại là tên/mã. `/tt ban kiem_sat 2` → ("kiem_sat", 2).
pub fn split_item_qty(tokens: &[String]) -> (String, u32) {
    if tokens.is_empty() {
        return (String::new(), 1);
    }
    if let Some(last) = tokens.last() {
        if let Ok(n) = last.parse::<u32>() {
            if tokens.len() >= 2 {
                return (tokens[..tokens.len() - 1].join(" "), n.max(1));
            }
            // Chỉ có 1 token mà là số → không phải tên vật phẩm.
            return (String::new(), n.max(1));
        }
    }
    (tokens.join(" "), 1)
}

// ── Đạo lữ (`/tt cp`) ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CpResult {
    Paired { partner_name: String },
    AlreadyPaired { current: String },
    TargetHasPartner { partner: String },
    SelfPair,
    TargetNotJoined,
}

/// Kết đôi đạo lữ 2 chiều: cả 2 hồ sơ cùng ghi nhau làm đạo lữ.
/// Đã có đôi (mình hoặc người kia) thì không kết thêm — phải hủy trước.
pub fn cp_pair(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    target_uid: &str,
) -> CpResult {
    if uid == target_uid {
        return CpResult::SelfPair;
    }
    let Some(target) = state.get(thread_id, target_uid).cloned() else {
        return CpResult::TargetNotJoined;
    };
    let me = state.get_or_create(thread_id, uid, name);
    if let Some(cur) = &me.partner_name {
        return CpResult::AlreadyPaired { current: cur.clone() };
    }
    if let Some(other) = &target.partner_name {
        return CpResult::TargetHasPartner { partner: other.clone() };
    }
    let target_name = target.name.clone();
    let my_name = me.name.clone();
    let me = state.get_or_create(thread_id, uid, name);
    me.partner_uid = Some(target_uid.to_string());
    me.partner_name = Some(target_name.clone());
    if let Some(t) = state.get_mut(thread_id, target_uid) {
        t.partner_uid = Some(uid.to_string());
        t.partner_name = Some(my_name);
    }
    CpResult::Paired { partner_name: target_name }
}

/// Hủy đạo lữ 2 chiều. Trả tên người cũ, None khi đang độc thân.
pub fn cp_break(state: &mut TuTienState, thread_id: &str, uid: &str) -> Option<String> {
    let old_uid = state.get(thread_id, uid)?.partner_uid.clone();
    let old_name = state.get(thread_id, uid)?.partner_name.clone();
    if let Some(p) = state.get_mut(thread_id, uid) {
        p.partner_uid = None;
        p.partner_name = None;
    }
    if let Some(other_uid) = old_uid {
        if let Some(t) = state.get_mut(thread_id, &other_uid) {
            t.partner_uid = None;
            t.partner_name = None;
        }
    }
    old_name
}

// ── Mặc trang bị (`/tt mac`) ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacResult {
    Equipped { name: String, power: i64, old: Option<String> },
    NotOwned,
    NotEquippable { name: String },
    NotFound,
}

/// Mặc vũ khí từ túi: món mới lên tay, món cũ (nếu có) về túi.
/// Chỉ mặc đồ mình có; đan dược và đồ không phải vũ khí thì không mặc được.
pub fn equip_item(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    query: &str,
) -> MacResult {
    let Some(def) = find_item(query) else {
        return MacResult::NotFound;
    };
    if def.kind != ItemKind::Weapon {
        return MacResult::NotEquippable { name: def.name.to_string() };
    }
    let p = state.get_or_create(thread_id, uid, name);
    let owned = p.inventory.get(def.code).copied().unwrap_or(0);
    if owned == 0 {
        return MacResult::NotOwned;
    }
    // Lấy món mới ra khỏi túi.
    let entry = p.inventory.entry(def.code.to_string()).or_insert(0);
    *entry = entry.saturating_sub(1);
    if *entry == 0 {
        p.inventory.remove(def.code);
    }
    // Món cũ về túi.
    let old = p.equipped_weapon.replace(def.code.to_string());
    let old_name = old.as_deref().and_then(find_item).map(|d| d.name.to_string());
    if let Some(old_code) = old {
        *p.inventory.entry(old_code).or_insert(0) += 1;
    }
    let power = p.power();
    MacResult::Equipped { name: def.name.to_string(), power, old: old_name }
}

// ── Bán đồ (`/tt ban`) ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BanResult {
    Sold { name: String, qty: u32, gained: i64 },
    NotOwned,
    Equipped,
    NotFound,
    NotEnoughQty { have: u32 },
    BadQty,
}

/// Bán vật phẩm trong túi lấy Linh Thạch (giá bán = 1/2 giá mua).
/// Vật phẩm đang mặc không bán được — phải tháo ra (mặc món khác) trước.
pub fn sell_item(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    query: &str,
    qty: u32,
) -> BanResult {
    if qty == 0 {
        return BanResult::BadQty;
    }
    let Some(def) = find_item(query) else {
        return BanResult::NotFound;
    };
    let p = state.get_or_create(thread_id, uid, name);
    if p.equipped_weapon.as_deref() == Some(def.code) {
        return BanResult::Equipped;
    }
    let owned = p.inventory.get(def.code).copied().unwrap_or(0);
    if owned == 0 {
        return BanResult::NotOwned;
    }
    if qty > owned {
        return BanResult::NotEnoughQty { have: owned };
    }
    let entry = p.inventory.entry(def.code.to_string()).or_insert(0);
    *entry = entry.saturating_sub(qty);
    if *entry == 0 {
        p.inventory.remove(def.code);
    }
    let gained = sell_price(def) * qty as i64;
    p.linh_thach += gained;
    BanResult::Sold { name: def.name.to_string(), qty, gained }
}

// ── Mua đồ (`/tt shop mua` / `/tt choden mua`) ────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuyResult {
    Bought { name: String, qty: u32, cost: i64, balance: i64 },
    NotEnough { need: i64, have: i64 },
    NotFound,
    NotInChoden,
    BadQty,
}

/// Mua vật phẩm: trừ Linh Thạch, cộng vào túi (đan → số viên đan trong
/// hồ sơ, ăn bằng `/tt an`). `choden=true` chỉ bán món trong danh sách
/// chợ đen hôm nay.
pub fn buy_item(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    query: &str,
    qty: u32,
    choden: bool,
    now_ms: u64,
) -> BuyResult {
    if qty == 0 {
        return BuyResult::BadQty;
    }
    let Some(def) = find_item(query) else {
        return BuyResult::NotFound;
    };
    if choden {
        let today = choden_items_for_day(saigon_day_number(now_ms));
        if !today.iter().any(|d| d.code == def.code) {
            return BuyResult::NotInChoden;
        }
    } else if CHODEN_ITEMS.iter().any(|d| d.code == def.code) {
        // Hàng hiếm chỉ bán ở chợ đen, không bán ở shop thường.
        return BuyResult::NotFound;
    }
    let cost = def.price * qty as i64;
    let p = state.get_or_create(thread_id, uid, name);
    if p.linh_thach < cost {
        return BuyResult::NotEnough { need: cost, have: p.linh_thach };
    }
    p.linh_thach -= cost;
    match def.kind {
        ItemKind::Pill => p.pills = p.pills.saturating_add(qty),
        ItemKind::Weapon => *p.inventory.entry(def.code.to_string()).or_insert(0) += qty,
    }
    let balance = p.linh_thach;
    BuyResult::Bought { name: def.name.to_string(), qty, cost, balance }
}

// ── Giao dịch (`/tt trade`) ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TradeResult {
    Item { name: String, qty: u32 },
    Lt { amount: i64 },
    NotOwned,
    NotEnoughQty { have: u32 },
    NotEnoughLt { have: i64 },
    Equipped,
    SelfTrade,
    TargetNotJoined,
    BadAmount,
    NotFound,
}

/// Chuyển vật phẩm hoặc Linh Thạch cho người chơi khác cùng nhóm.
/// Vật phẩm đang mặc không trade được. Chuyển thẳng + thẻ xác nhận
/// (không có bước xác nhận riêng — code hiện có chưa có chờ xác nhận).
pub fn trade_give(
    state: &mut TuTienState,
    thread_id: &str,
    from_uid: &str,
    from_name: &str,
    target_uid: &str,
    query: &str,
    qty: u32,
) -> TradeResult {
    if from_uid == target_uid {
        return TradeResult::SelfTrade;
    }
    if state.get(thread_id, target_uid).is_none() {
        return TradeResult::TargetNotJoined;
    }
    if qty == 0 {
        return TradeResult::BadAmount;
    }
    // Tiền: `/tt trade @người lt 500` (lt / linhthach / linh_thach).
    if matches!(fold_query(query).as_str(), "lt" | "linhthach") {
        let amount = qty as i64;
        let from = state.get_or_create(thread_id, from_uid, from_name);
        if from.linh_thach < amount {
            return TradeResult::NotEnoughLt { have: from.linh_thach };
        }
        from.linh_thach -= amount;
        if let Some(t) = state.get_mut(thread_id, target_uid) {
            t.linh_thach += amount;
        }
        return TradeResult::Lt { amount };
    }
    let Some(def) = find_item(query) else {
        return TradeResult::NotFound;
    };
    // Đan mua ở shop nằm trong `pills`, không nằm trong `inventory`.
    if def.kind == ItemKind::Pill {
        let from = state.get_or_create(thread_id, from_uid, from_name);
        if from.pills < qty {
            return if from.pills == 0 {
                TradeResult::NotOwned
            } else {
                TradeResult::NotEnoughQty { have: from.pills }
            };
        }
        from.pills -= qty;
        if let Some(t) = state.get_mut(thread_id, target_uid) {
            t.pills += qty;
        }
        return TradeResult::Item { name: def.name.to_string(), qty };
    }
    let from = state.get_or_create(thread_id, from_uid, from_name);
    if from.equipped_weapon.as_deref() == Some(def.code) {
        return TradeResult::Equipped;
    }
    let owned = from.inventory.get(def.code).copied().unwrap_or(0);
    if owned == 0 {
        return TradeResult::NotOwned;
    }
    if qty > owned {
        return TradeResult::NotEnoughQty { have: owned };
    }
    let entry = from.inventory.entry(def.code.to_string()).or_insert(0);
    *entry = entry.saturating_sub(qty);
    if *entry == 0 {
        from.inventory.remove(def.code);
    }
    if let Some(t) = state.get_mut(thread_id, target_uid) {
        *t.inventory.entry(def.code.to_string()).or_insert(0) += qty;
    }
    TradeResult::Item { name: def.name.to_string(), qty }
}

// ── PK (`/tt pk`) ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct PkFight {
    pub win: bool,
    pub rounds: u32,
    pub chance: f64,
    /// EXP người thách đấu nhận (thắng 100, thua 5).
    pub exp: u64,
    /// Linh Thạch người thách đấu nhận thêm (thắng: cướp từ người thua).
    pub lt_gained: i64,
    /// Linh Thạch người thua bị mất.
    pub lt_lost: i64,
    pub my_power: i64,
    pub foe_power: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PkResult {
    Fought(PkFight),
    Cooldown { remaining_ms: u64 },
    SelfPk,
    TargetNotJoined,
}

/// Đấu người chơi khác: thắng thua theo lực chiến 2 bên + ngẫu nhiên.
/// Thắng +100 EXP và cướp tối đa 100 Linh Thạch từ người thua (người
/// thua không mất đồ). Thua +5 EXP an ủi. Cooldown 5 phút cho người thách.
pub fn pk_fight(
    state: &mut TuTienState,
    thread_id: &str,
    uid: &str,
    name: &str,
    target_uid: &str,
    now_ms: u64,
    roll: f64,
) -> PkResult {
    if uid == target_uid {
        return PkResult::SelfPk;
    }
    let Some(foe) = state.get(thread_id, target_uid).cloned() else {
        return PkResult::TargetNotJoined;
    };
    let me = state.get_or_create(thread_id, uid, name);
    if now_ms < me.pk_blocked_until_ms {
        return PkResult::Cooldown { remaining_ms: me.pk_blocked_until_ms - now_ms };
    }
    me.pk_blocked_until_ms = now_ms + PK_COOLDOWN_MS;
    let my_power = me.power();
    let foe_power = foe.power();
    let chance = pk_win_chance(my_power, foe_power);
    let win = roll < chance;
    let rounds = stage_rounds(roll);
    if win {
        let steal = PK_WIN_LT.min(foe.linh_thach.max(0));
        me.exp += PK_WIN_EXP;
        me.linh_thach += steal;
        if let Some(t) = state.get_mut(thread_id, target_uid) {
            t.linh_thach -= steal;
        }
        PkResult::Fought(PkFight {
            win: true,
            rounds,
            chance,
            exp: PK_WIN_EXP,
            lt_gained: steal,
            lt_lost: steal,
            my_power,
            foe_power,
        })
    } else {
        me.exp += PK_LOSE_EXP;
        PkResult::Fought(PkFight {
            win: false,
            rounds,
            chance,
            exp: PK_LOSE_EXP,
            lt_gained: 0,
            lt_lost: 0,
            my_power,
            foe_power,
        })
    }
}

// ── BXH (`/tt bxh`) ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BxhKind {
    /// Lực chiến (mặc định).
    Lc,
    /// Linh Thạch.
    Lt,
    /// Đạo hạnh (cấp tu vi, hòa thì so EXP).
    Vip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BxhEntry {
    pub uid: String,
    pub name: String,
    pub value: i64,
    pub display: String,
}

/// Top 10 nhóm theo 1 tiêu chí (giảm dần). Hòa: lc/lt so tên cho ổn định;
/// vip (đạo hạnh) hòa cấp thì so tổng EXP.
pub fn bxh_ranking(state: &TuTienState, thread_id: &str, kind: BxhKind) -> Vec<BxhEntry> {
    let prefix = format!("{thread_id}:");
    let mut players: Vec<&Player> = state
        .players
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, p)| p)
        .collect();
    let key = |p: &Player| -> (i64, u64) {
        match kind {
            BxhKind::Lc => (p.power(), 0),
            BxhKind::Lt => (p.linh_thach, 0),
            BxhKind::Vip => (p.level() as i64, p.exp),
        }
    };
    players.sort_by(|a, b| key(b).cmp(&key(a)).then_with(|| a.name.cmp(&b.name)));
    players
        .into_iter()
        .take(10)
        .map(|p| match kind {
            BxhKind::Lc => BxhEntry {
                uid: p.uid.clone(),
                name: p.name.clone(),
                value: p.power(),
                display: crate::format_vi(p.power()),
            },
            BxhKind::Lt => BxhEntry {
                uid: p.uid.clone(),
                name: p.name.clone(),
                value: p.linh_thach,
                display: format!("{} LT", crate::format_vi(p.linh_thach)),
            },
            BxhKind::Vip => BxhEntry {
                uid: p.uid.clone(),
                name: p.name.clone(),
                value: p.level() as i64,
                display: format!("Cấp {} · {}", p.level(), p.realm()),
            },
        })
        .collect()
}

/// Hạng 1-based của 1 người trong bảng (0 = chưa có hồ sơ trong nhóm).
pub fn bxh_rank_of(state: &TuTienState, thread_id: &str, kind: BxhKind, uid: &str) -> u32 {
    let prefix = format!("{thread_id}:");
    let mut players: Vec<&Player> = state
        .players
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, p)| p)
        .collect();
    let key = |p: &Player| -> (i64, u64) {
        match kind {
            BxhKind::Lc => (p.power(), 0),
            BxhKind::Lt => (p.linh_thach, 0),
            BxhKind::Vip => (p.level() as i64, p.exp),
        }
    };
    players.sort_by(|a, b| key(b).cmp(&key(a)).then_with(|| a.name.cmp(&b.name)));
    players.iter().position(|p| p.uid == uid).map(|i| i as u32 + 1).unwrap_or(0)
}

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

    /// Game có đang bật trong nhóm không (vắng = TẮT — khớp
    /// `TuTienState::is_enabled`; web entry dùng để chặn link khi
    /// admin đã `/tt off`, giữ ngữ nghĩa on/off cũ).
    pub fn is_enabled(&self, thread_id: &str) -> bool {
        self.state.is_enabled(thread_id)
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

    /// Tick GĐ5 (boss tự động + đại chiến tự động): chạy
    /// `tutien_tick` rồi ghi file khi state đổi. Trả các event để
    /// router vẽ thẻ + gửi về từng nhóm.
    pub fn tick(&mut self, now_ms: u64) -> Vec<TuTienTickEvent> {
        let (events, changed) = tutien_tick(&mut self.state, now_ms);
        if changed {
            self.persist();
        }
        events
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
/// tin khớp 1 từ khóa subcommand GĐ1–GĐ3 (hoặc `tt join`/`tt out`).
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

fn menu_spec(game_on: bool, players: usize, boss_auto: bool, tm_auto: bool) -> serde_json::Value {
    let mut spec = tutien_canvas_spec(
        "menu",
        "PHI THĂNG TIÊN GIỚI",
        "Bí tịch tu tiên • Lệnh /tt",
        game_on,
        vec![
            ("Trạng thái", if game_on { "ĐANG MỞ".to_string() } else { "ĐANG TẮT".to_string() }),
            ("Boss tự động", if boss_auto { "BẬT".to_string() } else { "TẮT".to_string() }),
            ("Đại chiến 20h CN", if tm_auto { "BẬT".to_string() } else { "TẮT".to_string() }),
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
            "/tt luyen — Luyện đan (50 Linh Thạch, tỉ lệ theo cấp)".to_string(),
            "/tt an — Ăn đan trong hồ sơ để +EXP ngay".to_string(),
            "/tt duc — Đúc khí: rèn vũ khí +15 lực chiến/cấp".to_string(),
            "/tt ch — Cường hóa trang bị +10 lực chiến/cấp".to_string(),
            "/tt pet — Nhận linh thú rồi cho ăn để lên cấp".to_string(),
            "/tt pb — Phụ bản (thắng +EXP + Linh Thạch, chờ 30 phút)".to_string(),
            "/tt thap — Vạn Ma Tháp: leo từng tầng, thưởng tăng dần".to_string(),
            "/tt sanboss — Săn boss chung cả nhóm".to_string(),
            "/tt tm — Tông môn (xem / tạo / vào / rời)".to_string(),
            "/tt cp @người — Kết đôi đạo lữ · /tt cp huy — hủy đôi".to_string(),
            "/tt tui — Túi đồ · /tt mac <mã> — mặc vũ khí · /tt ban <mã> [sl] — bán đồ".to_string(),
            "/tt soi @người — Soi hồ sơ đạo hữu khác".to_string(),
            "/tt shop — Cửa hàng · /tt shop mua <mã> [sl] — mua đồ".to_string(),
            "/tt choden — Chợ đen (hàng hiếm đổi mỗi ngày)".to_string(),
            "/tt trade @người <mã/lt> [sl] — giao dịch đồ / Linh Thạch".to_string(),
            "/tt pk @người — Đấu PK (thắng +EXP + Linh Thạch)".to_string(),
            "/tt bxh [lc|lt|vip] — Bảng xếp hạng nhóm (top 10)".to_string(),
            "/tt boss — Xem boss hiện tại · /tt boss on | off — bật/tắt boss tự động (Admin bot hoặc QTV nhóm, boss xuất hiện 6 giờ/lần)".to_string(),
            "/tt tm auto on | off — Bật/tắt Đại chiến Tông Môn tự động (Chủ nhật 20:00 giờ Sài Gòn)".to_string(),
            "/tt reset — Xóa toàn bộ dữ liệu Tu Tiên của nhóm (Admin bot hoặc QTV nhóm, cần xác nhận 2 bước)".to_string(),
            "tt join / tt out — Bật/tắt gõ lệnh ngắn".to_string(),
            "/tt on | off — Bật/tắt game (Admin bot hoặc QTV nhóm)".to_string(),
        ],
        serde_json::json!({ "players": players }),
        if game_on {
            "BÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đã mở! Gõ /tt <lệnh> để bắt đầu tu luyện."
        } else {
            "BÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đang tắt. Gõ /tt on để mở game."
        },
    );
    // GĐ5: trạng thái thật của boss auto / đại chiến (spec GĐ1 hardcode
    // cả 2 là TẮT; renderer menu đọc 2 cờ này).
    spec["bossAuto"] = serde_json::json!(boss_auto);
    spec["daiChien"] = serde_json::json!(tm_auto);
    spec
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
            "🔥 /tt luyen — luyện đan tốn 50 Linh Thạch, thành công được 1 viên đan; /tt an — ăn đan +100 EXP + 10×cấp.".to_string(),
            "⚒️ /tt duc — đúc khí rèn vũ khí (+15 lực chiến/cấp); /tt ch — cường hóa trang bị (+10 lực chiến/cấp, thất bại từ cấp 3 rớt 1 cấp).".to_string(),
            "🦊 /tt pet — nhận linh thú theo Linh Căn, cho ăn bằng Linh Thạch để lên cấp (+lực chiến).".to_string(),
            "🏮 /tt pb — phụ bản: thắng +EXP + Linh Thạch, chờ 30 phút/lượt; /tt thap — leo Vạn Ma Tháp từng tầng, thưởng tăng theo tầng.".to_string(),
            "👹 /tt sanboss — boss chung cả nhóm, ai đánh cũng trừ HP; hạ boss thưởng lớn cho người kết liễu, boss mới sau 1 giờ.".to_string(),
            "👹 /tt boss — xem boss hiện tại; /tt boss on | off — bật/tắt boss tự động (Admin bot hoặc QTV nhóm, boss xuất hiện 6 giờ/lần, HP 1500 + 500×mỗi boss trước).".to_string(),
            "🏯 /tt tm — tông môn: /tt tm create [tên] lập tông (1000 Linh Thạch), /tt tm join [tên] vào tông, /tt tm out rời tông.".to_string(),
            "🏯 /tt tm auto on | off — bật/tắt Đại chiến Tông Môn tự động (Admin bot hoặc QTV nhóm): Chủ nhật 20:00 giờ Sài Gòn, 2 tông mạnh nhất đối đầu theo tổng lực chiến, thắng +200 EXP +300 Linh Thạch, thua +50 EXP +100 Linh Thạch.".to_string(),
            "💞 /tt cp @người — kết đôi đạo lữ (cả 2 phải join game); /tt cp huy — hủy đôi.".to_string(),
            "🎒 /tt tui — xem túi đồ; /tt mac <mã> — mặc vũ khí trong túi (+15 lực chiến/cấp, món cũ về túi); /tt ban <mã> [số lượng] — bán đồ lấy 1/2 giá mua (đồ đang mặc không bán được).".to_string(),
            "🔍 /tt soi @người — xem hồ sơ rút gọn của đạo hữu khác (cảnh giới, lực chiến, vũ khí, tông môn, đạo lữ).".to_string(),
            "🛒 /tt shop — cửa hàng: vũ khí + Tụ Khí Đan; /tt shop mua <mã> [số lượng] — mua bằng Linh Thạch.".to_string(),
            "🌑 /tt choden — chợ đen: hàng hiếm xoay vòng mỗi ngày, giá cao hơn shop; /tt choden mua <mã>.".to_string(),
            "🤝 /tt trade @người <mã vật phẩm/lt> [số lượng] — chuyển đồ hoặc Linh Thạch cho đạo hữu cùng nhóm.".to_string(),
            "⚔️ /tt pk @người — đấu PK theo lực chiến: thắng +100 EXP + tối đa 100 Linh Thạch, thua +5 EXP, chờ 5 phút/lượt.".to_string(),
            "🏆 /tt bxh [lc|lt|vip] — bảng xếp hạng nhóm top 10 theo lực chiến / Linh Thạch / đạo hạnh.".to_string(),
            "🧹 /tt reset — xóa toàn bộ dữ liệu Tu Tiên của nhóm (Admin bot hoặc QTV nhóm): gõ 1 lần để xin reset, gõ /tt reset xacnhan trong 5 phút để xác nhận; chỉ xóa dữ liệu game của nhóm này.".to_string(),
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
            // GĐ4: vũ khí đang mặc / tông môn / đạo lữ (soi cần).
            "weapon": p.equipped_weapon_name().unwrap_or("Chưa mặc vũ khí"),
            "sect": p.sect.clone().unwrap_or_else(|| "Chưa vào tông".to_string()),
            "partner": p.partner_name.clone().unwrap_or_else(|| "Chưa có đạo lữ".to_string()),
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

/// Thẻ luyện đan / đúc khí / cường hóa (kind `"luyen"` / `"duc"` / `"ch"`):
/// renderer `tutien.rs::render_chetao`.
// NOTE (user 2026-11-30 ~11:38, chê mẫu thiết kế xấu): KHÔNG gửi kèm
// GIF luyện đan/boss mẫu w1/w2 — các GIF này đã bỏ hẳn, thiết kế lại
// sau GĐ5 theo 4 nguồn thật (xem `~/workspace/jt-tt-redesign-refs.md`).
fn chetao_spec(
    kind: &str,
    title: &str,
    item: String,
    from: String,
    to: String,
    materials: String,
    success_rate: u32,
    success: bool,
    game_on: bool,
    caption: String,
) -> serde_json::Value {
    tutien_canvas_spec(
        kind,
        title,
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "kind": title,
            "item": item,
            "from": from,
            "to": to,
            "materials": materials,
            "success_rate": success_rate,
            "success": success,
        }),
        &caption,
    )
}

/// Thẻ pet (kind `"pet"`): renderer `tutien.rs::render_pet`.
fn pet_spec(p: &Player, game_on: bool, note: &str) -> serde_json::Value {
    let pet = p.pet.as_ref().expect("thẻ pet chỉ vẽ khi đã có pet");
    let power = power_of_gear(0, 0, pet.level);
    tutien_canvas_spec(
        "pet",
        "LINH THÚ",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Linh thú", pet.name.clone()),
            ("Cấp", format!("{}", pet.level)),
            ("Lực chiến pet", format!("+{}", crate::format_vi(power))),
        ],
        vec![],
        serde_json::json!({
            "name": pet.name,
            "kind": format!("{} Linh Thú", pet.element.name()),
            "level": pet.level,
            "element": pet.element.name(),
            "skill": pet_skill_for(pet.element),
            "power": power as u64,
        }),
        note,
    )
}

/// Thẻ phụ bản / Vạn Ma Tháp (kind `"pb"` / `"thap"`): renderer
/// `tutien.rs::render_cuaai`. Kết quả trận ghi trong `reward` để hiện
/// NGAY trên thẻ (renderer cửa ải không có trường thắng/thua riêng).
fn cuaai_spec(
    kind: &str,
    title: &str,
    name: String,
    floor: u32,
    max_floor: u32,
    monster: String,
    reward: String,
    game_on: bool,
    caption: String,
) -> serde_json::Value {
    tutien_canvas_spec(
        kind,
        title,
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "kind": title,
            "name": name,
            "floor": floor,
            "max_floor": max_floor,
            "monster": monster,
            "reward": reward,
            "cmd": format!("/tt {kind}"),
        }),
        &caption,
    )
}

/// Thẻ săn boss (kind `"boss"`): renderer `tutien.rs::render_boss`.
/// KHÔNG gửi kèm GIF boss mẫu w1/w2 (user chê xấu, bỏ hẳn — xem NOTE
/// ở `chetao_spec`).
fn boss_spec(hit: &BossHit, game_on: bool) -> serde_json::Value {
    let hp_pct = if hit.hp_max > 0 {
        (hit.hp_now.max(0) as f64 / hit.hp_max as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let reward = if hit.killed {
        format!(
            "ĐÃ HẠ BOSS! Người kết liễu +{} EXP · +{} Linh Thạch · {} người tham gia khác cũng được thưởng.",
            crate::format_vi(BOSS_KILL_EXP as i64),
            crate::format_vi(BOSS_KILL_LT),
            hit.participants_rewarded,
        )
    } else {
        format!(
            "Gây {} sát thương · +{} EXP · +{} Linh Thạch.",
            crate::format_vi(hit.damage),
            crate::format_vi(hit.exp as i64),
            crate::format_vi(hit.lt),
        )
    };
    let caption = if hit.killed {
        let mut c = format!(
            "HẠ BOSS {}! Đòn kết liễu gây {} sát thương — +{} EXP · +{} Linh Thạch.",
            hit.boss_name,
            crate::format_vi(hit.damage),
            crate::format_vi(hit.exp as i64),
            crate::format_vi(hit.lt),
        );
        if hit.leveled_up {
            c.push_str(&format!(" Lên cấp {}!", hit.new_level));
        }
        c.push_str(" Boss mới xuất hiện sau 60 phút.");
        c
    } else if hit.spawned {
        format!(
            "BOSS {} XUẤT HIỆN! Đánh {} sát thương (HP còn {}/{}). +{} EXP · +{} Linh Thạch.",
            hit.boss_name,
            crate::format_vi(hit.damage),
            crate::format_vi(hit.hp_now),
            crate::format_vi(hit.hp_max),
            crate::format_vi(hit.exp as i64),
            crate::format_vi(hit.lt),
        )
    } else {
        format!(
            "Đánh boss {} — gây {} sát thương (HP còn {}/{}). +{} EXP · +{} Linh Thạch.",
            hit.boss_name,
            crate::format_vi(hit.damage),
            crate::format_vi(hit.hp_now),
            crate::format_vi(hit.hp_max),
            crate::format_vi(hit.exp as i64),
            crate::format_vi(hit.lt),
        )
    };
    let spec = tutien_canvas_spec(
        "boss",
        "SĂN BOSS",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "name": hit.boss_name,
            "hp_pct": hp_pct,
            "reward": reward,
            "time_left": if hit.killed {
                "Boss mới xuất hiện sau 60 phút".to_string()
            } else {
                "Boss đang hoành hành — cả nhóm cùng đánh".to_string()
            },
            "location": format!("{} — khu vực trung tâm", stage_zone_name(hit.spawn_index)),
        }),
        &caption,
    );
    spec
}

/// Thẻ tông môn (kind `"tm"`): renderer `tutien.rs::render_tongmon`.
/// Thẻ boss tự động xuất hiện (kind `"boss_spawn"`, GĐ5): renderer
/// `tutien.rs::render_boss_spawn` đã có từ GĐ3, giờ mới nối dây.
fn boss_auto_spec(spawn: &BossAutoSpawn, game_on: bool) -> serde_json::Value {
    tutien_canvas_spec(
        "boss_spawn",
        "BOSS XUẤT HIỆN!",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "name": &spawn.name,
            "hp_pct": 1.0,
            "reward": format!(
                "Kết liễu +{} EXP · +{} Linh Thạch · tham gia +{} EXP +{} Linh Thạch.",
                crate::format_vi(BOSS_KILL_EXP as i64),
                crate::format_vi(BOSS_KILL_LT),
                crate::format_vi(BOSS_PARTICIPANT_EXP as i64),
                crate::format_vi(BOSS_PARTICIPANT_LT),
            ),
            "time_left": "Boss tự động · 6 giờ/lần".to_string(),
            "location": "Tiên giới".to_string(),
        }),
        &format!(
            "👹 BOSS XUẤT HIỆN! {} (HP {}) — gõ /tt sanboss để tham chiến! Kết liễu +{} EXP +{} Linh Thạch.",
            spawn.name,
            crate::format_vi(spawn.hp_max),
            crate::format_vi(BOSS_KILL_EXP as i64),
            crate::format_vi(BOSS_KILL_LT),
        ),
    )
}

/// Thẻ kết quả đại chiến Tông Môn tự động (kind `"daichien"`, GĐ5):
/// renderer `tutien.rs::render_daichien` đã có từ GĐ3, giờ mới nối
/// dây. Điểm + người thắng ghi vào `prize`/`caption` (renderer cũ
/// không có ô điểm riêng — không vẽ lại mẫu thẻ, thiết kế lại sau GĐ5).
fn tm_war_spec(war: &TmWarResult, game_on: bool) -> serde_json::Value {
    tutien_canvas_spec(
        "daichien",
        "ĐẠI CHIẾN TÔNG MÔN",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "clan_a": &war.sect_a,
            "clan_b": &war.sect_b,
            "time": "20h00 Chủ Nhật".to_string(),
            "prize": format!(
                "{} thắng {} — {} · Thắng +{} EXP +{} LT · Thua +{} EXP +{} LT",
                war.winner,
                crate::format_vi(war.score_a),
                crate::format_vi(war.score_b),
                crate::format_vi(TM_WAR_EXP_WIN as i64),
                crate::format_vi(TM_WAR_LT_WIN),
                crate::format_vi(TM_WAR_EXP_LOSE as i64),
                crate::format_vi(TM_WAR_LT_LOSE),
            ),
        }),
        &format!(
            "🏯 ĐẠI CHIẾN TÔNG MÔN! {} thắng {} ({} — {})! Thắng +{} EXP +{} LT, thua +{} EXP +{} LT.",
            war.winner,
            if war.winner == war.sect_a { &war.sect_b } else { &war.sect_a },
            crate::format_vi(war.score_a),
            crate::format_vi(war.score_b),
            crate::format_vi(TM_WAR_EXP_WIN as i64),
            crate::format_vi(TM_WAR_LT_WIN),
            crate::format_vi(TM_WAR_EXP_LOSE as i64),
            crate::format_vi(TM_WAR_LT_LOSE),
        ),
    )
}

fn tm_spec(sect: &Sect, game_on: bool) -> serde_json::Value {
    tutien_canvas_spec(
        "tm",
        "TÔNG MÔN",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Tông chủ", sect.leader_name.clone()),
            ("Thành viên", format!("{}/{}", sect.members.len(), SECT_MAX_MEMBERS)),
        ],
        vec![],
        serde_json::json!({
            "name": sect.name,
            "level": sect.level,
            "members": sect.members.len(),
            "max_members": SECT_MAX_MEMBERS,
            "contribution": sect.contribution,
            "leader": sect.leader_name,
        }),
        &format!(
            "Tông môn {} — cấp {}, {} thành viên, tông chủ {}.",
            sect.name,
            sect.level,
            sect.members.len(),
            sect.leader_name,
        ),
    )
}

/// Thẻ túi đồ (kind `"tui"`): vũ khí đang mặc + đan + kho đồ.
/// Gọi khi túi không trống; túi trống → thẻ notice ở dispatcher.
fn tui_spec(p: &Player, game_on: bool) -> serde_json::Value {
    let mut items: Vec<serde_json::Value> = Vec::new();
    if let Some(def) = p.equipped_weapon.as_deref().and_then(find_item) {
        items.push(serde_json::json!({
            "name": format!("{} ★ đang mặc", def.name),
            "qty": 1,
            "tag": def.tag,
            "rarity": def.rarity,
        }));
    }
    if p.pills > 0 {
        items.push(serde_json::json!({
            "name": "Tụ Khí Đan",
            "qty": p.pills,
            "tag": "Đan",
            "rarity": "Thượng phẩm",
        }));
    }
    let mut inv: Vec<(&String, &u32)> = p.inventory.iter().collect();
    inv.sort_by(|a, b| a.0.cmp(b.0));
    for (code, qty) in inv {
        match find_item(code) {
            Some(def) => items.push(serde_json::json!({
                "name": def.name,
                "qty": qty,
                "tag": def.tag,
                "rarity": def.rarity,
            })),
            None => items.push(serde_json::json!({
                "name": code,
                "qty": qty,
                "tag": "Đồ",
                "rarity": "Thường",
            })),
        }
    }
    let used = items.len() as u32;
    tutien_canvas_spec(
        "tui",
        "TÚI ĐỒ",
        "Phi Thăng Tiên Giới",
        game_on,
        vec![
            ("Vũ khí đang mặc", p.equipped_weapon_name().unwrap_or("Chưa mặc").to_string()),
            ("Linh Thạch", format!("{} 💎", crate::format_vi(p.linh_thach))),
        ],
        vec![],
        serde_json::json!({
            "items": items,
            "used": used,
            "cap": TUI_CAP,
        }),
        &format!(
            "Túi đồ của {} — {} món ({} ô), Linh Thạch {}.",
            p.name,
            p.bag_count(),
            used,
            crate::format_vi(p.linh_thach),
        ),
    )
}

/// Thẻ cửa hàng / chợ đen (kind `"shop"` / `"choden"`).
fn shop_spec(items: &[&ItemDef], balance: i64, choden: bool, date: &str, game_on: bool) -> serde_json::Value {
    let list: Vec<serde_json::Value> = items
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": d.name,
                "price": d.price,
                "desc": d.desc,
                "tag": d.tag,
            })
        })
        .collect();
    let (kind, title, subtitle) = if choden {
        ("choden", "CHỢ ĐEN", format!("Hàng hiếm xoay vòng • {date}"))
    } else {
        ("shop", "CỬA HÀNG", "Phi Thăng Tiên Giới".to_string())
    };
    let caption = if choden {
        format!("Chợ đen hôm nay ({date}) — gõ /tt choden mua <mã> để mua hàng hiếm.")
    } else {
        "Cửa hàng Tu Tiên — gõ /tt shop mua <mã> [số lượng] để mua.".to_string()
    };
    tutien_canvas_spec(
        kind,
        title,
        &subtitle,
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "items": list,
            "balance": balance,
            "date": date,
        }),
        &caption,
    )
}

/// Thẻ kết quả PK (kind `"pk"`): 2 đấu thủ + người thắng + thưởng.
fn pk_spec(f: &PkFight, me: &Player, foe: &Player, game_on: bool) -> serde_json::Value {
    let (winner, reward) = if f.win {
        (
            1u32,
            format!(
                "{} thắng sau {} hiệp — +{} EXP · +{} Linh Thạch",
                me.name,
                f.rounds,
                crate::format_vi(f.exp as i64),
                crate::format_vi(f.lt_gained),
            ),
        )
    } else {
        (
            2u32,
            format!(
                "{} thắng sau {} hiệp — bạn +{} EXP an ủi",
                foe.name,
                f.rounds,
                crate::format_vi(f.exp as i64),
            ),
        )
    };
    tutien_canvas_spec(
        "pk",
        "ĐẤU TRƯỜNG PK",
        "Kẻ thắng làm vua — kẻ thua mất Linh Thạch",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "p1": { "name": me.name, "luc_chien": me.power() },
            "p2": { "name": foe.name, "luc_chien": foe.power() },
            "winner": winner,
            "rounds": f.rounds,
            "reward": reward,
        }),
        &format!(
            "PK: {} (LC {}) vs {} (LC {}) — {}.",
            me.name,
            crate::format_vi(me.power()),
            foe.name,
            crate::format_vi(foe.power()),
            if f.win {
                format!("{} thắng!", me.name)
            } else {
                format!("{} thắng!", foe.name)
            },
        ),
    )
}

/// Thẻ BXH nhóm (kind `"bxh"`): top 10 + hạng của người gọi.
fn bxh_spec(kind: BxhKind, entries: &[BxhEntry], me_rank: u32, game_on: bool) -> serde_json::Value {
    let (kind_str, title) = match kind {
        BxhKind::Lc => ("lc", "BẢNG XẾP HẠNG — LỰC CHIẾN"),
        BxhKind::Lt => ("lt", "BẢNG XẾP HẠNG — LINH THẠCH"),
        BxhKind::Vip => ("vip", "BẢNG XẾP HẠNG — ĐẠO HẠNH"),
    };
    let list: Vec<serde_json::Value> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            serde_json::json!({
                "rank": i as u32 + 1,
                "name": e.name,
                "value": e.display,
            })
        })
        .collect();
    tutien_canvas_spec(
        "bxh",
        title,
        "Top 10 đạo hữu mạnh nhất tiên giới",
        game_on,
        vec![],
        vec![],
        serde_json::json!({
            "kind": kind_str,
            "entries": list,
            "me_rank": me_rank,
        }),
        &format!(
            "Bảng xếp hạng {} — {} đạo hữu trong nhóm.",
            match kind {
                BxhKind::Lc => "lực chiến",
                BxhKind::Lt => "Linh Thạch",
                BxhKind::Vip => "đạo hạnh",
            },
            entries.len(),
        ),
    )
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

/// `/tt tm auto [on|off]` (GĐ5): bật/tắt Đại chiến Tông Môn tự động
/// theo nhóm. Chỉ admin bot role 2 hoặc QTV nhóm (`can_toggle`).
fn tm_auto_command(
    state: &mut TuTienState,
    thread_id: &str,
    can_toggle: bool,
    game_on: bool,
    args: &[String],
) -> TuTienOutput {
    let sub = args.get(2).map(|a| a.to_lowercase()).unwrap_or_default();
    match sub.as_str() {
        "on" | "off" => {
            if !can_toggle {
                return TuTienOutput::card(
                    notice_spec(
                        "⛔ KHÔNG CÓ QUYỀN",
                        game_on,
                        vec!["Chỉ Admin bot hoặc QTV nhóm mới bật/tắt được đại chiến tự động."
                            .to_string()],
                    ),
                    false,
                );
            }
            let want_on = sub == "on";
            if want_on == state.is_tm_auto(thread_id) {
                return TuTienOutput::card(
                    notice_spec(
                        if want_on { "🏯 ĐẠI CHIẾN ĐANG BẬT" } else { "🏯 ĐẠI CHIẾN ĐANG TẮT" },
                        game_on,
                        vec![if want_on {
                            "Đại chiến Tông Môn tự động đã bật trong nhóm này rồi — Chủ nhật 20:00 giờ Sài Gòn."
                                .to_string()
                        } else {
                            "Đại chiến Tông Môn tự động đã tắt trong nhóm này rồi.".to_string()
                        }],
                    ),
                    false,
                );
            }
            state.set_tm_auto(thread_id, want_on);
            TuTienOutput::card(
                notice_spec(
                    if want_on { "✅ ĐÃ BẬT ĐẠI CHIẾN TỰ ĐỘNG" } else { "🚫 ĐÃ TẮT ĐẠI CHIẾN TỰ ĐỘNG" },
                    game_on,
                    vec![if want_on {
                        "Đại chiến Tông Môn sẽ tự diễn ra Chủ nhật 20:00 giờ Sài Gòn — 2 tông mạnh nhất nhóm đối đầu."
                            .to_string()
                    } else {
                        "Đại chiến Tông Môn không tự diễn ra nữa.".to_string()
                    }],
                ),
                true,
            )
        }
        "" => TuTienOutput::card(
            notice_spec(
                "🏯 ĐẠI CHIẾN TỰ ĐỘNG",
                game_on,
                vec![
                    format!(
                        "Trạng thái: {} (bật/tắt bằng /tt tm auto on | off).",
                        if state.is_tm_auto(thread_id) { "BẬT" } else { "TẮT" }
                    ),
                    "Đại chiến diễn ra Chủ nhật 20:00 giờ Sài Gòn — 2 tông mạnh nhất nhóm đối đầu theo tổng lực chiến.".to_string(),
                    "Thắng +200 EXP +300 Linh Thạch, thua +50 EXP +100 Linh Thạch cho mọi thành viên 2 tông.".to_string(),
                ],
            ),
            false,
        ),
        _ => TuTienOutput::card(
            notice_spec(
                "🏯 ĐẠI CHIẾN TỰ ĐỘNG",
                game_on,
                vec![
                    "/tt tm auto — xem trạng thái đại chiến tự động.".to_string(),
                    "/tt tm auto on | off — bật/tắt (Admin bot hoặc QTV nhóm).".to_string(),
                ],
            ),
            false,
        ),
    }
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
        "" => TuTienOutput::card(menu_spec(
                game_on,
                state.player_count(thread_id),
                state.is_boss_auto(thread_id),
                state.is_tm_auto(thread_id),
            ), false),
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
        // ── GĐ5: boss tự động (xem / bật / tắt) ──
        "boss" => {
            let sub = args.get(1).map(|a| a.to_lowercase()).unwrap_or_default();
            match sub.as_str() {
                "on" | "off" => {
                    if !can_toggle {
                        return TuTienOutput::card(
                            notice_spec(
                                "⛔ KHÔNG CÓ QUYỀN",
                                game_on,
                                vec!["Chỉ Admin bot hoặc QTV nhóm mới bật/tắt được boss tự động."
                                    .to_string()],
                            ),
                            false,
                        );
                    }
                    let want_on = sub == "on";
                    if want_on == state.is_boss_auto(thread_id) {
                        return TuTienOutput::card(
                            notice_spec(
                                if want_on { "👹 BOSS TỰ ĐỘNG ĐANG BẬT" } else { "👹 BOSS TỰ ĐỘNG ĐANG TẮT" },
                                game_on,
                                vec![if want_on {
                                    "Boss tự động đã bật trong nhóm này rồi — boss mới xuất hiện 6 giờ/lần."
                                        .to_string()
                                } else {
                                    "Boss tự động đã tắt trong nhóm này rồi.".to_string()
                                }],
                            ),
                            false,
                        );
                    }
                    state.set_boss_auto(thread_id, want_on);
                    TuTienOutput::card(
                        notice_spec(
                            if want_on { "✅ ĐÃ BẬT BOSS TỰ ĐỘNG" } else { "🚫 ĐÃ TẮT BOSS TỰ ĐỘNG" },
                            game_on,
                            vec![if want_on {
                                "Boss sẽ tự xuất hiện 6 giờ/lần trong nhóm này — cả nhóm gõ /tt sanboss để đánh."
                                    .to_string()
                            } else {
                                "Boss không tự xuất hiện nữa — muốn đánh boss thì gõ /tt sanboss để triệu hồi."
                                    .to_string()
                            }],
                        ),
                        true,
                    )
                }
                "" => {
                    if !game_on {
                        return TuTienOutput::none(false);
                    }
                    let mut lines = vec![format!(
                        "Boss tự động: {} (bật/tắt bằng /tt boss on | off).",
                        if state.is_boss_auto(thread_id) { "BẬT — boss mới 6 giờ/lần" } else { "TẮT" }
                    )];
                    match state.bosses.get(thread_id) {
                        Some(b) if b.respawn_at_ms == 0 => {
                            let pct =
                                if b.hp_max > 0 { (b.hp_now.max(0) * 100 / b.hp_max).max(0) } else { 0 };
                            lines.push(format!(
                                "👹 {} — HP {}/{} ({}%) — gõ /tt sanboss để đánh.",
                                b.name,
                                crate::format_vi(b.hp_now),
                                crate::format_vi(b.hp_max),
                                pct
                            ));
                        }
                        Some(b) if now_ms < b.respawn_at_ms => {
                            let secs = (b.respawn_at_ms - now_ms) / 1000;
                            lines.push(if secs >= 60 {
                                format!(
                                    "Boss vừa bị hạ — boss mới xuất hiện sau {} phút {:02} giây.",
                                    secs / 60,
                                    secs % 60
                                )
                            } else {
                                format!("Boss vừa bị hạ — boss mới xuất hiện sau {secs} giây.")
                            });
                        }
                        Some(_) => {
                            lines.push(
                                "Boss mới sắp xuất hiện — gõ /tt sanboss để triệu hồi.".to_string(),
                            );
                        }
                        None => lines.push(
                            "Chưa có boss nào — gõ /tt sanboss để triệu hồi boss đầu tiên.".to_string(),
                        ),
                    }
                    TuTienOutput::card(notice_spec("👹 BOSS", true, lines), false)
                }
                _ => TuTienOutput::card(
                    notice_spec(
                        "👹 BOSS TỰ ĐỘNG",
                        game_on,
                        vec![
                            "/tt boss — xem boss hiện tại.".to_string(),
                            "/tt boss on | off — bật/tắt boss tự động (Admin bot hoặc QTV nhóm)."
                                .to_string(),
                        ],
                    ),
                    false,
                ),
            }
        }
        // ── GĐ5: reset dữ liệu game theo nhóm (2 bước, chỉ admin/QTV) ──
        "reset" => {
            if !can_toggle {
                return TuTienOutput::card(
                    notice_spec(
                        "⛔ KHÔNG CÓ QUYỀN",
                        game_on,
                        vec!["Chỉ Admin bot hoặc QTV nhóm mới reset được dữ liệu Tu Tiên của nhóm."
                            .to_string()],
                    ),
                    false,
                );
            }
            let sub = args.get(1).map(|a| a.to_lowercase()).unwrap_or_default();
            match sub.as_str() {
                "" => {
                    state.reset_pending.insert(
                        thread_id.to_string(),
                        ResetPending {
                            uid: uid.to_string(),
                            expires_at_ms: now_ms + RESET_CONFIRM_WINDOW_MS,
                        },
                    );
                    TuTienOutput::card(
                        notice_spec(
                            "⚠️ XÁC NHẬN RESET GAME",
                            game_on,
                            vec![
                                "Reset sẽ XÓA HẾT dữ liệu Tu Tiên của nhóm này: toàn bộ hồ sơ người chơi, boss, tông môn, cờ boss/tm tự động."
                                    .to_string(),
                                "Dữ liệu nhóm khác và dữ liệu ngoài game (rank, topchat, config…) KHÔNG bị ảnh hưởng."
                                    .to_string(),
                                "Để xác nhận, chính bạn gõ: /tt reset xacnhan (trong 5 phút).".to_string(),
                            ],
                        ),
                        true,
                    )
                }
                "xacnhan" => {
                    let pending = state.reset_pending.get(thread_id).cloned();
                    match pending {
                        None => TuTienOutput::card(
                            notice_spec(
                                "🧹 KHÔNG CÓ YÊU CẦU RESET",
                                game_on,
                                vec!["Chưa có yêu cầu reset nào đang chờ — gõ /tt reset trước để xin reset."
                                    .to_string()],
                            ),
                            false,
                        ),
                        Some(p) if p.uid != uid => TuTienOutput::card(
                            notice_spec(
                                "🧹 KHÔNG PHẢI NGƯỜI XIN RESET",
                                game_on,
                                vec!["Chỉ người đã gõ /tt reset mới được xác nhận (gõ /tt reset để xin reset mới)."
                                    .to_string()],
                            ),
                            false,
                        ),
                        Some(p) if now_ms > p.expires_at_ms => {
                            state.reset_pending.remove(thread_id);
                            TuTienOutput::card(
                                notice_spec(
                                    "🧹 YÊU CẦU RESET ĐÃ HẾT HẠN",
                                    game_on,
                                    vec!["Đã quá 5 phút kể từ lúc xin reset — gõ lại /tt reset để xin reset mới."
                                        .to_string()],
                                ),
                                true,
                            )
                        }
                        Some(_) => {
                            let removed = wipe_group(state, thread_id);
                            TuTienOutput::card(
                                notice_spec(
                                    "✅ ĐÃ RESET GAME",
                                    game_on,
                                    vec![format!(
                                        "Đã xóa {removed} hồ sơ người chơi + boss + tông môn của nhóm này. Game bắt đầu lại từ đầu — gõ /tt hoso để tạo hồ sơ mới."
                                    )],
                                ),
                                true,
                            )
                        }
                    }
                }
                _ => TuTienOutput::card(
                    notice_spec(
                        "🧹 RESET GAME",
                        game_on,
                        vec![
                            "/tt reset — xin reset dữ liệu Tu Tiên của nhóm này.".to_string(),
                            "/tt reset xacnhan — xác nhận trong 5 phút (chỉ người xin reset)."
                                .to_string(),
                        ],
                    ),
                    false,
                ),
            }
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
        // ── GĐ3: luyện đan / ăn đan / đúc khí / cường hóa / pet /
        //    phụ bản / Vạn Ma Tháp / săn boss / tông môn ──
        "luyen" | "duc" | "an" | "ch" | "pet" | "pb" | "thap" | "sanboss" | "tm" => {
            // GĐ5: `/tt tm auto on|off` — bật/tắt Đại chiến tự động.
            // Chặn TRƯỚC cửa game TẮT: cờ auto là cài đặt nhóm, bật/tắt
            // được cả khi game đang tắt (hiệu lực khi game bật lại).
            if first == "tm"
                && args.get(1).map(|a| a.eq_ignore_ascii_case("auto")).unwrap_or(false)
            {
                return tm_auto_command(state, thread_id, can_toggle, game_on, &args);
            }
            if !game_on {
                return TuTienOutput::none(false);
            }
            let roll: f64 = rand::thread_rng().gen();
            match first.as_str() {
                "luyen" => match luyen_attempt(state, thread_id, uid, name, now_ms, roll) {
                    LuyenResult::Success { pills, cost, chance } => TuTienOutput::card(
                        chetao_spec(
                            "luyen",
                            "LUYỆN ĐAN",
                            "Tụ Khí Đan".to_string(),
                            format!("{} Linh Thạch", crate::format_vi(cost)),
                            "Tụ Khí Đan ×1".to_string(),
                            format!("{} Linh Thạch · Lửa lò đan", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            true,
                            true,
                            format!("Luyện đan thành công! +1 viên Tụ Khí Đan (đang có {pills} viên) — ăn bằng /tt an."),
                        ),
                        true,
                    ),
                    LuyenResult::Fail { cost, chance } => TuTienOutput::card(
                        chetao_spec(
                            "luyen",
                            "LUYỆN ĐAN",
                            "Tụ Khí Đan".to_string(),
                            format!("{} Linh Thạch", crate::format_vi(cost)),
                            "Không thành đan".to_string(),
                            format!("{} Linh Thạch · Lửa lò đan", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            false,
                            true,
                            format!(
                                "Luyện đan thất bại — mất {} Linh Thạch, không được đan. Thử lại sau {} phút.",
                                crate::format_vi(cost),
                                LUYEN_COOLDOWN_MS / 60_000,
                            ),
                        ),
                        true,
                    ),
                    LuyenResult::NotEnough { need, have } => TuTienOutput::card(
                        notice_spec(
                            "💎 KHÔNG ĐỦ LINH THẠCH",
                            true,
                            vec![
                                format!(
                                    "Luyện đan cần {} Linh Thạch, bạn đang có {}.",
                                    crate::format_vi(need),
                                    crate::format_vi(have),
                                ),
                                "Điểm danh /tt diemdanh hoặc vượt ải /tt va để kiếm thêm.".to_string(),
                            ],
                        ),
                        false,
                    ),
                    LuyenResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("🔥 LÒ ĐAN CHƯA NGUỘI", "Lò đan đang nguội", remaining_ms, true),
                        false,
                    ),
                },
                "an" => match eat_pill(state, thread_id, uid, name) {
                    EatPillResult::Ate { exp, pills_left, leveled_up, new_level } => {
                        let mut lines = vec![
                            format!("+{} EXP — đan dược đã ngấm vào kinh mạch.", crate::format_vi(exp as i64)),
                            format!("Còn {pills_left} viên đan trong hồ sơ."),
                        ];
                        if leveled_up {
                            let realm = state.get(thread_id, uid).map(|p| p.realm()).unwrap_or_default();
                            lines.push(format!("🎉 LÊN CẤP {new_level} — {realm}!"));
                        }
                        TuTienOutput::card(
                            notice_spec("🍵 ĂN ĐAN", true, lines),
                            true,
                        )
                    }
                    EatPillResult::NoPills => TuTienOutput::card(
                        notice_spec(
                            "🍵 KHÔNG CÓ ĐAN",
                            true,
                            vec![
                                "Bạn chưa có viên đan nào trong hồ sơ.".to_string(),
                                "Luyện đan bằng /tt luyen (50 Linh Thạch/lần) rồi quay lại.".to_string(),
                            ],
                        ),
                        false,
                    ),
                },
                "duc" => match duc_attempt(state, thread_id, uid, name, roll) {
                    DucResult::Success { old_level, new_level, cost, chance, power } => TuTienOutput::card(
                        chetao_spec(
                            "duc",
                            "ĐÚC KHÍ",
                            format!("Vũ khí cấp {new_level}"),
                            format!("Vũ khí cấp {old_level}"),
                            format!("Vũ khí cấp {new_level}"),
                            format!("{} Linh Thạch · Lửa rèn", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            true,
                            true,
                            format!("Đúc khí thành công! Vũ khí lên cấp {new_level} — lực chiến {power} (+15)."),
                        ),
                        true,
                    ),
                    DucResult::Fail { level, cost, chance } => TuTienOutput::card(
                        chetao_spec(
                            "duc",
                            "ĐÚC KHÍ",
                            format!("Vũ khí cấp {level}"),
                            format!("Vũ khí cấp {level}"),
                            format!("Vũ khí cấp {level}"),
                            format!("{} Linh Thạch · Lửa rèn", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            false,
                            true,
                            format!(
                                "Đúc khí thất bại — mất {} Linh Thạch, vũ khí giữ nguyên cấp {}.",
                                crate::format_vi(cost),
                                level,
                            ),
                        ),
                        true,
                    ),
                    DucResult::NotEnough { need, have } => TuTienOutput::card(
                        notice_spec(
                            "💎 KHÔNG ĐỦ LINH THẠCH",
                            true,
                            vec![format!(
                                "Đúc khí cần {} Linh Thạch, bạn đang có {}.",
                                crate::format_vi(need),
                                crate::format_vi(have),
                            )],
                        ),
                        false,
                    ),
                },
                "ch" => match ch_attempt(state, thread_id, uid, name, now_ms, roll) {
                    ChResult::Success { old_level, new_level, cost, chance, power } => TuTienOutput::card(
                        chetao_spec(
                            "ch",
                            "CƯỜNG HÓA",
                            format!("Trang bị cấp {new_level}"),
                            format!("Cấp {old_level}"),
                            format!("Cấp {new_level}"),
                            format!("{} Linh Thạch · Đá cường hóa", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            true,
                            true,
                            format!("Cường hóa thành công! Trang bị lên cấp {new_level} — lực chiến {power} (+10)."),
                        ),
                        true,
                    ),
                    ChResult::Fail { old_level, new_level, dropped, cost, chance } => TuTienOutput::card(
                        chetao_spec(
                            "ch",
                            "CƯỜNG HÓA",
                            format!("Trang bị cấp {new_level}"),
                            format!("Cấp {old_level}"),
                            if dropped {
                                format!("Cấp {new_level} (RỚT 1 CẤP)")
                            } else {
                                format!("Cấp {new_level} (giữ nguyên)")
                            },
                            format!("{} Linh Thạch · Đá cường hóa", crate::format_vi(cost)),
                            (chance * 100.0) as u32,
                            false,
                            true,
                            if dropped {
                                format!(
                                    "Cường hóa thất bại — RỚT 1 CẤP: trang bị từ cấp {old_level} xuống cấp {new_level}. Mất {} Linh Thạch.",
                                    crate::format_vi(cost),
                                )
                            } else {
                                format!(
                                    "Cường hóa thất bại — mất {} Linh Thạch, trang bị giữ nguyên cấp {new_level}.",
                                    crate::format_vi(cost),
                                )
                            },
                        ),
                        true,
                    ),
                    ChResult::NotEnough { need, have } => TuTienOutput::card(
                        notice_spec(
                            "💎 KHÔNG ĐỦ LINH THẠCH",
                            true,
                            vec![format!(
                                "Cường hóa cần {} Linh Thạch, bạn đang có {}.",
                                crate::format_vi(need),
                                crate::format_vi(have),
                            )],
                        ),
                        false,
                    ),
                    ChResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("⚒️ ĐANG RÈN LẠI", "Trang bị đang hồi phục sau lần rèn", remaining_ms, true),
                        false,
                    ),
                },
                "pet" => match pet_action(state, thread_id, uid, name, roll) {
                    PetResult::Adopted { name: pet_name, element, .. } => {
                        let p = state.get(thread_id, uid).expect("vừa nhận pet phải có hồ sơ").clone();
                        TuTienOutput::card(
                            pet_spec(
                                &p,
                                true,
                                &format!(
                                    "Nhận linh thú {} ({} Linh Căn) — cấp 1, +20 lực chiến! Cho ăn bằng /tt pet để lên cấp.",
                                    pet_name,
                                    element.name(),
                                ),
                            ),
                            true,
                        )
                    }
                    PetResult::Fed { name: pet_name, level, power, .. } => {
                        let p = state.get(thread_id, uid).expect("vừa cho ăn phải có hồ sơ").clone();
                        TuTienOutput::card(
                            pet_spec(
                                &p,
                                true,
                                &format!("Cho {pet_name} ăn — pet lên cấp {level}! Lực chiến {power}."),
                            ),
                            true,
                        )
                    }
                    PetResult::NotEnough { need, have } => TuTienOutput::card(
                        notice_spec(
                            "💎 KHÔNG ĐỦ LINH THẠCH",
                            true,
                            vec![format!(
                                "Cho pet ăn cần {} Linh Thạch, bạn đang có {}.",
                                crate::format_vi(need),
                                crate::format_vi(have),
                            )],
                        ),
                        false,
                    ),
                },
                "pb" => match pb_attempt(state, thread_id, uid, name, now_ms, roll) {
                    PbResult::Fought(f) => {
                        let pb_no = f.clears_fought + 1;
                        let zone = stage_zone_name(pb_no);
                        let monster = stage_monster_name(pb_no);
                        if f.win {
                            TuTienOutput::card(
                                cuaai_spec(
                                    "pb",
                                    "PHỤ BẢN",
                                    format!("Phụ Bản {pb_no} — {zone}"),
                                    f.new_clears,
                                    20,
                                    monster.to_string(),
                                    format!(
                                        "THẮNG! +{} EXP · +{} Linh Thạch",
                                        crate::format_vi(f.exp as i64),
                                        crate::format_vi(f.lt),
                                    ),
                                    true,
                                    format!(
                                        "Phụ bản {pb_no} thắng! +{} EXP · +{} Linh Thạch. Đã qua {} phụ bản.",
                                        crate::format_vi(f.exp as i64),
                                        crate::format_vi(f.lt),
                                        f.new_clears,
                                    ),
                                ),
                                true,
                            )
                        } else {
                            TuTienOutput::card(
                                cuaai_spec(
                                    "pb",
                                    "PHỤ BẢN",
                                    format!("Phụ Bản {pb_no} — {zone}"),
                                    f.new_clears,
                                    20,
                                    monster.to_string(),
                                    "THUA — +5 EXP an ủi".to_string(),
                                    true,
                                    format!(
                                        "Phụ bản {pb_no} thua — quái {monster} quá mạnh. +5 EXP an ủi, thử lại sau {} phút.",
                                        PB_COOLDOWN_MS / 60_000,
                                    ),
                                ),
                                true,
                            )
                        }
                    }
                    PbResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("🏮 PHỤ BẢN ĐANG HỒI", "Phụ bản đang hồi chiêu", remaining_ms, true),
                        false,
                    ),
                },
                "thap" => match thap_attempt(state, thread_id, uid, name, now_ms, roll) {
                    ThapResult::Fought(f) => {
                        let monster = format!("Ma Tướng tầng {}", f.floor_fought);
                        if f.win {
                            TuTienOutput::card(
                                cuaai_spec(
                                    "thap",
                                    "VẠN MA THÁP",
                                    "Vạn Ma Tháp".to_string(),
                                    f.new_floor,
                                    100,
                                    monster,
                                    format!(
                                        "THẮNG TẦNG {}! +{} EXP · +{} Linh Thạch",
                                        f.floor_fought,
                                        crate::format_vi(f.exp as i64),
                                        crate::format_vi(f.lt),
                                    ),
                                    true,
                                    format!(
                                        "Leo tháp thắng tầng {}! Lên tầng {} — +{} EXP · +{} Linh Thạch.",
                                        f.floor_fought,
                                        f.new_floor,
                                        crate::format_vi(f.exp as i64),
                                        crate::format_vi(f.lt),
                                    ),
                                ),
                                true,
                            )
                        } else {
                            TuTienOutput::card(
                                cuaai_spec(
                                    "thap",
                                    "VẠN MA THÁP",
                                    "Vạn Ma Tháp".to_string(),
                                    f.new_floor,
                                    100,
                                    monster,
                                    format!("THUA TẦNG {} — +5 EXP an ủi", f.floor_fought),
                                    true,
                                    format!(
                                        "Leo tháp thua tầng {} — ở lại tầng, thử lại sau {} phút.",
                                        f.floor_fought,
                                        THAP_LOSE_COOLDOWN_MS / 60_000,
                                    ),
                                ),
                                true,
                            )
                        }
                    }
                    ThapResult::Cooldown { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("🗼 THÁP ĐANG HỒI", "Vừa thua ở tháp, đang hồi sức", remaining_ms, true),
                        false,
                    ),
                },
                "sanboss" => match boss_attack(state, thread_id, uid, name, now_ms, roll) {
                    BossResult::Hit(hit) => TuTienOutput::card(boss_spec(&hit, true), true),
                    BossResult::Waiting { remaining_ms } => TuTienOutput::card(
                        cooldown_notice("👹 BOSS ĐÃ BỊ HẠ", "Boss vừa bị hạ, boss mới xuất hiện sau", remaining_ms, true),
                        false,
                    ),
                },
                _ => {
                    // "tm" — xem / tạo / vào / rời tông.
                    let sub = args.get(1).map(|a| a.to_lowercase()).unwrap_or_default();
                    match sub.as_str() {
                        "create" => {
                            if args.len() < 3 {
                                return TuTienOutput::card(
                                    notice_spec(
                                        "🏯 TÊN TÔNG TRỐNG",
                                        true,
                                        vec!["Gõ /tt tm create [tên tông] — tên 1–20 ký tự.".to_string()],
                                    ),
                                    false,
                                );
                            }
                            let raw = args[2..].join(" ");
                            match tm_create(state, thread_id, uid, name, &raw) {
                                SectCreateResult::Created => {
                                    let sect_name =
                                        state.get(thread_id, uid).and_then(|p| p.sect.clone()).unwrap_or_default();
                                    let sect = state
                                        .find_sect(thread_id, &sect_name)
                                        .expect("vừa lập tông phải có tông")
                                        .clone();
                                    TuTienOutput::card(tm_spec(&sect, true), true)
                                }
                                SectCreateResult::AlreadyInSect => {
                                    let cur = state
                                        .get(thread_id, uid)
                                        .and_then(|p| p.sect.clone())
                                        .unwrap_or_default();
                                    TuTienOutput::card(
                                        notice_spec(
                                            "🏯 ĐÃ CÓ TÔNG",
                                            true,
                                            vec![
                                                format!("Bạn đã ở trong tông {cur} rồi."),
                                                "Rời tông trước bằng /tt tm out rồi mới lập tông mới.".to_string(),
                                            ],
                                        ),
                                        false,
                                    )
                                }
                                SectCreateResult::NameTaken => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 TÊN TÔNG ĐÃ CÓ",
                                        true,
                                        vec![
                                            format!("Trong nhóm đã có tông tên {raw} rồi, chọn tên khác."),
                                            "Xem tông của mình bằng /tt tm.".to_string(),
                                        ],
                                    ),
                                    false,
                                ),
                                SectCreateResult::NameInvalid => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 TÊN TÔNG KHÔNG HỢP LỆ",
                                        true,
                                        vec!["Tên tông 1–20 ký tự, chỉ chữ, số và khoảng trắng.".to_string()],
                                    ),
                                    false,
                                ),
                                SectCreateResult::NotEnough { need, have } => TuTienOutput::card(
                                    notice_spec(
                                        "💎 KHÔNG ĐỦ LINH THẠCH",
                                        true,
                                        vec![format!(
                                            "Lập tông cần {} Linh Thạch, bạn đang có {}.",
                                            crate::format_vi(need),
                                            crate::format_vi(have),
                                        )],
                                    ),
                                    false,
                                ),
                            }
                        }
                        "join" => {
                            if args.len() < 3 {
                                return TuTienOutput::card(
                                    notice_spec(
                                        "🏯 CHƯA GHI TÊN TÔNG",
                                        true,
                                        vec!["Gõ /tt tm join [tên tông] để xin vào tông.".to_string()],
                                    ),
                                    false,
                                );
                            }
                            let raw = args[2..].join(" ");
                            match tm_join(state, thread_id, uid, name, &raw) {
                                SectJoinResult::Joined => {
                                    let sect_name =
                                        state.get(thread_id, uid).and_then(|p| p.sect.clone()).unwrap_or_default();
                                    let sect = state
                                        .find_sect(thread_id, &sect_name)
                                        .expect("vừa vào tông phải có tông")
                                        .clone();
                                    TuTienOutput::card(tm_spec(&sect, true), true)
                                }
                                SectJoinResult::AlreadyInSect => {
                                    let cur = state
                                        .get(thread_id, uid)
                                        .and_then(|p| p.sect.clone())
                                        .unwrap_or_default();
                                    TuTienOutput::card(
                                        notice_spec(
                                            "🏯 ĐÃ CÓ TÔNG",
                                            true,
                                            vec![
                                                format!("Bạn đã ở trong tông {cur} rồi."),
                                                "Rời tông trước bằng /tt tm out rồi mới vào tông khác.".to_string(),
                                            ],
                                        ),
                                        false,
                                    )
                                }
                                SectJoinResult::NotFound => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 KHÔNG TÌM THẤY TÔNG",
                                        true,
                                        vec![
                                            format!("Trong nhóm chưa có tông tên {raw}."),
                                            "Lập tông mới bằng /tt tm create [tên].".to_string(),
                                        ],
                                    ),
                                    false,
                                ),
                                SectJoinResult::Full => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 TÔNG ĐÃ ĐẦY",
                                        true,
                                        vec![format!("Tông {raw} đã đủ {SECT_MAX_MEMBERS} thành viên.")],
                                    ),
                                    false,
                                ),
                            }
                        }
                        "out" => {
                            let cur = state.get(thread_id, uid).and_then(|p| p.sect.clone());
                            match tm_out(state, thread_id, uid) {
                                SectOutResult::Left => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 ĐÃ RỜI TÔNG",
                                        true,
                                        vec![format!(
                                            "Bạn đã rời tông {}.",
                                            cur.unwrap_or_default()
                                        )],
                                    ),
                                    true,
                                ),
                                SectOutResult::Disbanded => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 TÔNG ĐÃ GIẢI TÁN",
                                        true,
                                        vec![
                                            format!("Bạn là tông chủ — rời tông nên tông {} đã giải tán.", cur.unwrap_or_default()),
                                            "Mọi thành viên đều mất tông.".to_string(),
                                        ],
                                    ),
                                    true,
                                ),
                                SectOutResult::NoSect => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 CHƯA CÓ TÔNG",
                                        true,
                                        vec!["Bạn chưa vào tông môn nào.".to_string()],
                                    ),
                                    false,
                                ),
                            }
                        }
                        "" => {
                            // /tt tm trần → thẻ thông tin tông của mình.
                            let cur = state.get(thread_id, uid).and_then(|p| p.sect.clone());
                            match cur {
                                Some(sect_name) => match state.find_sect(thread_id, &sect_name) {
                                    Some(sect) => {
                                        let sect = sect.clone();
                                        TuTienOutput::card(tm_spec(&sect, true), false)
                                    }
                                    None => TuTienOutput::card(
                                        notice_spec(
                                            "🏯 CHƯA CÓ TÔNG MÔN",
                                            true,
                                            vec![
                                                "Bạn chưa vào tông môn nào.".to_string(),
                                                "Lập tông: /tt tm create [tên] (1000 Linh Thạch).".to_string(),
                                                "Vào tông: /tt tm join [tên].".to_string(),
                                            ],
                                        ),
                                        false,
                                    ),
                                },
                                None => TuTienOutput::card(
                                    notice_spec(
                                        "🏯 CHƯA CÓ TÔNG MÔN",
                                        true,
                                        vec![
                                            "Bạn chưa vào tông môn nào.".to_string(),
                                            "Lập tông: /tt tm create [tên] (1000 Linh Thạch).".to_string(),
                                            "Vào tông: /tt tm join [tên].".to_string(),
                                        ],
                                    ),
                                    false,
                                ),
                            }
                        }
                        _ => TuTienOutput::card(
                            notice_spec(
                                "🏯 TÔNG MÔN",
                                true,
                                vec![
                                    "/tt tm — xem tông môn của mình.".to_string(),
                                    "/tt tm create [tên] — lập tông mới (1000 Linh Thạch).".to_string(),
                                    "/tt tm join [tên] — xin vào tông có sẵn.".to_string(),
                                    "/tt tm out — rời tông (tông chủ rời → tông giải tán).".to_string(),
                                ],
                            ),
                            false,
                        ),
                    }
                }
            }
        }
        // ── GĐ4: đạo lữ / túi đồ / mặc / bán / soi / shop / chợ đen /
        //    giao dịch / PK / BXH ──
        "cp" | "tui" | "mac" | "ban" | "soi" | "shop" | "choden" | "trade" | "pk" | "bxh" => {
            if !game_on {
                return TuTienOutput::none(false);
            }
            let roll: f64 = rand::thread_rng().gen();
            // Đích @người: tên hiển thị (gõ cả tên có khoảng trắng) hoặc uid số.
            let target_of = |state: &TuTienState, tokens: &[String]| -> Option<(String, String)> {
                if tokens.is_empty() {
                    return None;
                }
                resolve_target(state, thread_id, &tokens.join(" "))
            };
            match first.as_str() {
                "cp" => {
                    let sub = args.get(1).map(|a| a.to_lowercase()).unwrap_or_default();
                    if sub == "huy" {
                        return match cp_break(state, thread_id, uid) {
                            Some(old) => TuTienOutput::card(
                                notice_spec(
                                    "💔 ĐÃ HỦY ĐẠO LỮ",
                                    true,
                                    vec![format!("Bạn và {old} đã hủy đạo lữ, đường ai nấy tu.")],
                                ),
                                true,
                            ),
                            None => TuTienOutput::card(
                                notice_spec(
                                    "💞 CHƯA CÓ ĐẠO LỮ",
                                    true,
                                    vec!["Bạn đang độc thân — kết đôi bằng /tt cp @người.".to_string()],
                                ),
                                false,
                            ),
                        };
                    }
                    let Some((target_uid, target_name)) = target_of(state, &args[1..]) else {
                        return TuTienOutput::card(
                            notice_spec(
                                "💞 CHƯA GHI TÊN ĐẠO LỮ",
                                true,
                                vec![
                                    "Gõ /tt cp @người để kết đôi (người đó phải đã join game).".to_string(),
                                    "Hủy đôi: /tt cp huy.".to_string(),
                                ],
                            ),
                            false,
                        );
                    };
                    match cp_pair(state, thread_id, uid, name, &target_uid) {
                        CpResult::Paired { partner_name } => TuTienOutput::card(
                            notice_spec(
                                "💞 KẾT ĐÔI THÀNH CÔNG",
                                true,
                                vec![
                                    format!("{name} ❤️ {partner_name} — từ nay song tu cùng nhau!"),
                                    "Xem đạo lữ của mình bằng /tt hoso.".to_string(),
                                ],
                            ),
                            true,
                        ),
                        CpResult::AlreadyPaired { current } => TuTienOutput::card(
                            notice_spec(
                                "💞 ĐÃ CÓ ĐẠO LỮ",
                                true,
                                vec![
                                    format!("Bạn đã có đạo lữ là {current} rồi."),
                                    "Muốn đổi thì hủy trước bằng /tt cp huy.".to_string(),
                                ],
                            ),
                            false,
                        ),
                        CpResult::TargetHasPartner { partner } => TuTienOutput::card(
                            notice_spec(
                                "💞 NGƯỜI ĐÓ ĐÃ CÓ ĐÔI",
                                true,
                                vec![format!("{target_name} đã có đạo lữ là {partner} rồi.")],
                            ),
                            false,
                        ),
                        CpResult::SelfPair => TuTienOutput::card(
                            notice_spec(
                                "💞 KHÔNG TỰ KẾT ĐÔI",
                                true,
                                vec!["Không tự kết đôi với chính mình được.".to_string()],
                            ),
                            false,
                        ),
                        CpResult::TargetNotJoined => TuTienOutput::card(
                            notice_spec(
                                "💞 NGƯỜI ĐÓ CHƯA TU TIÊN",
                                true,
                                vec![format!("{target_name} chưa join game — bảo họ gõ /tt hoso trước.")],
                            ),
                            false,
                        ),
                    }
                }
                "tui" => {
                    let p = state.get_or_create(thread_id, uid, name).clone();
                    let empty = p.inventory.is_empty() && p.pills == 0 && p.equipped_weapon.is_none();
                    if empty {
                        TuTienOutput::card(
                            notice_spec(
                                "🎒 TÚI TRỐNG",
                                true,
                                vec![
                                    "Túi đồ của bạn đang trống.".to_string(),
                                    "Mua đồ bằng /tt shop hoặc /tt choden.".to_string(),
                                ],
                            ),
                            false,
                        )
                    } else {
                        TuTienOutput::card(tui_spec(&p, true), false)
                    }
                }
                "mac" => {
                    if args.len() < 2 {
                        return TuTienOutput::card(
                            notice_spec(
                                "⚔️ CHƯA GHI TÊN ĐỒ",
                                true,
                                vec!["Gõ /tt mac <tên/mã vật phẩm> — xem đồ trong túi bằng /tt tui.".to_string()],
                            ),
                            false,
                        );
                    }
                    let query = args[1..].join(" ");
                    match equip_item(state, thread_id, uid, name, &query) {
                        MacResult::Equipped { name: item_name, power, old } => {
                            let mut lines = vec![
                                format!("Đã mặc {item_name} — lực chiến hiện tại {power}."),
                            ];
                            if let Some(old_name) = old {
                                lines.push(format!("{old_name} đã về lại túi."));
                            }
                            TuTienOutput::card(notice_spec("⚔️ ĐÃ MẶC TRANG BỊ", true, lines), true)
                        }
                        MacResult::NotOwned => TuTienOutput::card(
                            notice_spec(
                                "⚔️ KHÔNG CÓ MÓN ĐÓ",
                                true,
                                vec![
                                    "Bạn không có vật phẩm này trong túi.".to_string(),
                                    "Mua ở /tt shop hoặc /tt choden rồi mặc.".to_string(),
                                ],
                            ),
                            false,
                        ),
                        MacResult::NotEquippable { name: item_name } => TuTienOutput::card(
                            notice_spec(
                                "⚔️ KHÔNG MẶC ĐƯỢC",
                                true,
                                vec![format!("{item_name} không phải vũ khí nên không mặc được.")],
                            ),
                            false,
                        ),
                        MacResult::NotFound => TuTienOutput::card(
                            notice_spec(
                                "⚔️ KHÔNG TÌM THẤY ĐỒ",
                                true,
                                vec![
                                    format!("Không có vật phẩm tên {query}."),
                                    "Xem đồ trong túi bằng /tt tui.".to_string(),
                                ],
                            ),
                            false,
                        ),
                    }
                }
                "ban" => {
                    if args.len() < 2 {
                        return TuTienOutput::card(
                            notice_spec(
                                "💰 CHƯA GHI TÊN ĐỒ",
                                true,
                                vec!["Gõ /tt ban <tên/mã vật phẩm> [số lượng] — giá bán = 1/2 giá mua.".to_string()],
                            ),
                            false,
                        );
                    }
                    let (query, qty) = split_item_qty(&args[1..]);
                    match sell_item(state, thread_id, uid, name, &query, qty) {
                        BanResult::Sold { name: item_name, qty: sold, gained } => {
                            TuTienOutput::card(
                                notice_spec(
                                    "💰 ĐÃ BÁN ĐỒ",
                                    true,
                                    vec![format!(
                                        "Đã bán {item_name} ×{sold} — +{} Linh Thạch.",
                                        crate::format_vi(gained),
                                    )],
                                ),
                                true,
                            )
                        }
                        BanResult::NotOwned => TuTienOutput::card(
                            notice_spec(
                                "💰 KHÔNG CÓ MÓN ĐÓ",
                                true,
                                vec!["Bạn không có vật phẩm này trong túi.".to_string()],
                            ),
                            false,
                        ),
                        BanResult::Equipped => TuTienOutput::card(
                            notice_spec(
                                "💰 ĐANG MẶC KHÔNG BÁN ĐƯỢC",
                                true,
                                vec!["Vật phẩm đang mặc không bán được — mặc món khác trước rồi bán.".to_string()],
                            ),
                            false,
                        ),
                        BanResult::NotFound => TuTienOutput::card(
                            notice_spec(
                                "💰 KHÔNG TÌM THẤY ĐỒ",
                                true,
                                vec![format!("Không có vật phẩm tên {query}.")],
                            ),
                            false,
                        ),
                        BanResult::NotEnoughQty { have } => TuTienOutput::card(
                            notice_spec(
                                "💰 KHÔNG ĐỦ SỐ LƯỢNG",
                                true,
                                vec![format!("Bạn chỉ có {have} món này trong túi.")],
                            ),
                            false,
                        ),
                        BanResult::BadQty => TuTienOutput::card(
                            notice_spec(
                                "💰 SỐ LƯỢNG KHÔNG HỢP LỆ",
                                true,
                                vec!["Số lượng bán phải từ 1 trở lên.".to_string()],
                            ),
                            false,
                        ),
                    }
                }
                "soi" => {
                    let Some((target_uid, _)) = target_of(state, &args[1..]) else {
                        return TuTienOutput::card(
                            notice_spec(
                                "🔍 CHƯA GHI TÊN NGƯỜI SOI",
                                true,
                                vec!["Gõ /tt soi @người để xem hồ sơ của họ.".to_string()],
                            ),
                            false,
                        );
                    };
                    match state.get(thread_id, &target_uid).cloned() {
                        Some(p) => TuTienOutput::card(hoso_spec(&p, true), false),
                        None => TuTienOutput::card(
                            notice_spec(
                                "🔍 NGƯỜI ĐÓ CHƯA TU TIÊN",
                                true,
                                vec!["Người này chưa join game Tu Tiên.".to_string()],
                            ),
                            false,
                        ),
                    }
                }
                "shop" => {
                    // /tt shop mua <mã> [sl] — mua; /tt shop trần — xem hàng.
                    let rest = &args[1..];
                    let buy_tokens: Option<&[String]> = if rest.first().map(|a| a.eq_ignore_ascii_case("mua")).unwrap_or(false) {
                        Some(&rest[1..])
                    } else if !rest.is_empty() {
                        Some(rest)
                    } else {
                        None
                    };
                    match buy_tokens {
                        Some(tokens) => {
                            if tokens.is_empty() {
                                return TuTienOutput::card(
                                    notice_spec(
                                        "🛒 CHƯA GHI TÊN ĐỒ",
                                        true,
                                        vec!["Gõ /tt shop mua <tên/mã> [số lượng].".to_string()],
                                    ),
                                    false,
                                );
                            }
                            let (query, qty) = split_item_qty(tokens);
                            match buy_item(state, thread_id, uid, name, &query, qty, false, now_ms) {
                                BuyResult::Bought { name: item_name, qty: bought, cost, balance } => {
                                    TuTienOutput::card(
                                        notice_spec(
                                            "🛒 ĐÃ MUA ĐỒ",
                                            true,
                                            vec![
                                                format!(
                                                    "Đã mua {item_name} ×{bought} — -{} Linh Thạch, còn {}.",
                                                    crate::format_vi(cost),
                                                    crate::format_vi(balance),
                                                ),
                                                "Xem túi bằng /tt tui, mặc vũ khí bằng /tt mac <mã>.".to_string(),
                                            ],
                                        ),
                                        true,
                                    )
                                }
                                BuyResult::NotEnough { need, have } => TuTienOutput::card(
                                    notice_spec(
                                        "💎 KHÔNG ĐỦ LINH THẠCH",
                                        true,
                                        vec![format!(
                                            "Mua đồ cần {} Linh Thạch, bạn đang có {}.",
                                            crate::format_vi(need),
                                            crate::format_vi(have),
                                        )],
                                    ),
                                    false,
                                ),
                                BuyResult::NotFound => TuTienOutput::card(
                                    notice_spec(
                                        "🛒 KHÔNG BÁN MÓN ĐÓ",
                                        true,
                                        vec![
                                            format!("Cửa hàng không bán {query}."),
                                            "Hàng hiếm chỉ có ở chợ đen /tt choden.".to_string(),
                                        ],
                                    ),
                                    false,
                                ),
                                BuyResult::NotInChoden => TuTienOutput::card(
                                    notice_spec("🛒 KHÔNG BÁN MÓN ĐÓ", true, vec!["Món này không bán ở cửa hàng.".to_string()]),
                                    false,
                                ),
                                BuyResult::BadQty => TuTienOutput::card(
                                    notice_spec(
                                        "🛒 SỐ LƯỢNG KHÔNG HỢP LỆ",
                                        true,
                                        vec!["Số lượng mua phải từ 1 trở lên.".to_string()],
                                    ),
                                    false,
                                ),
                            }
                        }
                        None => {
                            let balance =
                                state.get(thread_id, uid).map(|p| p.linh_thach).unwrap_or(0);
                            let items: Vec<&ItemDef> = SHOP_ITEMS.iter().collect();
                            TuTienOutput::card(
                                shop_spec(&items, balance, false, &saigon_date(now_ms), true),
                                false,
                            )
                        }
                    }
                }
                "choden" => {
                    let today = choden_items_for_day(saigon_day_number(now_ms));
                    let rest = &args[1..];
                    let buy_tokens: Option<&[String]> = if rest.first().map(|a| a.eq_ignore_ascii_case("mua")).unwrap_or(false) {
                        Some(&rest[1..])
                    } else if !rest.is_empty() {
                        Some(rest)
                    } else {
                        None
                    };
                    match buy_tokens {
                        Some(tokens) => {
                            if tokens.is_empty() {
                                return TuTienOutput::card(
                                    notice_spec(
                                        "🌑 CHƯA GHI TÊN ĐỒ",
                                        true,
                                        vec!["Gõ /tt choden mua <mã> — hàng hôm nay xem bằng /tt choden.".to_string()],
                                    ),
                                    false,
                                );
                            }
                            let (query, qty) = split_item_qty(tokens);
                            match buy_item(state, thread_id, uid, name, &query, qty, true, now_ms) {
                                BuyResult::Bought { name: item_name, qty: bought, cost, balance } => {
                                    TuTienOutput::card(
                                        notice_spec(
                                            "🌑 ĐÃ MUA HÀNG HIẾM",
                                            true,
                                            vec![format!(
                                                "Đã mua {item_name} ×{bought} ở chợ đen — -{} Linh Thạch, còn {}.",
                                                crate::format_vi(cost),
                                                crate::format_vi(balance),
                                            )],
                                        ),
                                        true,
                                    )
                                }
                                BuyResult::NotEnough { need, have } => TuTienOutput::card(
                                    notice_spec(
                                        "💎 KHÔNG ĐỦ LINH THẠCH",
                                        true,
                                        vec![format!(
                                            "Mua đồ cần {} Linh Thạch, bạn đang có {}.",
                                            crate::format_vi(need),
                                            crate::format_vi(have),
                                        )],
                                    ),
                                    false,
                                ),
                                BuyResult::NotInChoden => TuTienOutput::card(
                                    notice_spec(
                                        "🌑 KHÔNG CÓ HÀNG HÔM NAY",
                                        true,
                                        vec![
                                            format!("Hôm nay chợ đen không bán {query}."),
                                            "Hàng hiếm xoay vòng mỗi ngày — xem lại bằng /tt choden.".to_string(),
                                        ],
                                    ),
                                    false,
                                ),
                                BuyResult::NotFound => TuTienOutput::card(
                                    notice_spec(
                                        "🌑 KHÔNG CÓ MÓN ĐÓ",
                                        true,
                                        vec![format!("Chợ đen không có vật phẩm tên {query}.")],
                                    ),
                                    false,
                                ),
                                BuyResult::BadQty => TuTienOutput::card(
                                    notice_spec(
                                        "🌑 SỐ LƯỢNG KHÔNG HỢP LỆ",
                                        true,
                                        vec!["Số lượng mua phải từ 1 trở lên.".to_string()],
                                    ),
                                    false,
                                ),
                            }
                        }
                        None => {
                            let balance =
                                state.get(thread_id, uid).map(|p| p.linh_thach).unwrap_or(0);
                            TuTienOutput::card(
                                shop_spec(&today, balance, true, &saigon_date(now_ms), true),
                                false,
                            )
                        }
                    }
                }
                "trade" => {
                    let rest = &args[1..];
                    if rest.len() < 2 {
                        return TuTienOutput::card(
                            notice_spec(
                                "🤝 CHƯA ĐỦ THÔNG TIN",
                                true,
                                vec![
                                    "Gõ /tt trade @người <mã vật phẩm/lt> [số lượng].".to_string(),
                                    "Vd: /tt trade @An kiem_sat 1 · /tt trade @An lt 500.".to_string(),
                                ],
                            ),
                            false,
                        );
                    }
                    // Số cuối là số lượng, token trước đó là vật phẩm/tiền,
                    // phần còn lại là tên người nhận.
                    let (item_tokens, qty) = if rest
                        .last()
                        .map(|t| t.parse::<u32>().is_ok())
                        .unwrap_or(false)
                    {
                        (&rest[..rest.len() - 1], rest.last().unwrap().parse::<u32>().unwrap_or(1))
                    } else {
                        (rest, 1u32)
                    };
                    if item_tokens.len() < 2 {
                        return TuTienOutput::card(
                            notice_spec(
                                "🤝 CHƯA GHI VẬT PHẨM",
                                true,
                                vec!["Gõ /tt trade @người <mã vật phẩm/lt> [số lượng].".to_string()],
                            ),
                            false,
                        );
                    }
                    let item_query = item_tokens.last().unwrap().clone();
                    let target_tokens = &item_tokens[..item_tokens.len() - 1];
                    let Some((target_uid, target_name)) = target_of(state, target_tokens) else {
                        return TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG TÌM THẤY NGƯỜI NHẬN",
                                true,
                                vec!["Tag đúng tên đạo hữu trong nhóm (người đó phải đã join game).".to_string()],
                            ),
                            false,
                        );
                    };
                    match trade_give(state, thread_id, uid, name, &target_uid, &item_query, qty) {
                        TradeResult::Item { name: item_name, qty: sent } => TuTienOutput::card(
                            notice_spec(
                                "🤝 ĐÃ GIAO DỊCH",
                                true,
                                vec![format!("Đã chuyển {item_name} ×{sent} cho {target_name}.")],
                            ),
                            true,
                        ),
                        TradeResult::Lt { amount } => TuTienOutput::card(
                            notice_spec(
                                "🤝 ĐÃ GIAO DỊCH",
                                true,
                                vec![format!(
                                    "Đã chuyển {} Linh Thạch cho {target_name}.",
                                    crate::format_vi(amount),
                                )],
                            ),
                            true,
                        ),
                        TradeResult::NotOwned => TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG CÓ MÓN ĐÓ",
                                true,
                                vec!["Bạn không có vật phẩm này trong túi.".to_string()],
                            ),
                            false,
                        ),
                        TradeResult::NotEnoughQty { have } => TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG ĐỦ SỐ LƯỢNG",
                                true,
                                vec![format!("Bạn chỉ có {have} món này.")],
                            ),
                            false,
                        ),
                        TradeResult::NotEnoughLt { have } => TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG ĐỦ LINH THẠCH",
                                true,
                                vec![format!("Bạn đang có {} Linh Thạch.", crate::format_vi(have))],
                            ),
                            false,
                        ),
                        TradeResult::Equipped => TuTienOutput::card(
                            notice_spec(
                                "🤝 ĐANG MẶC KHÔNG TRADE ĐƯỢC",
                                true,
                                vec!["Vật phẩm đang mặc không giao dịch được — mặc món khác trước.".to_string()],
                            ),
                            false,
                        ),
                        TradeResult::SelfTrade => TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG TỰ GIAO DỊCH",
                                true,
                                vec!["Không giao dịch với chính mình được.".to_string()],
                            ),
                            false,
                        ),
                        TradeResult::TargetNotJoined => TuTienOutput::card(
                            notice_spec(
                                "🤝 NGƯỜI ĐÓ CHƯA TU TIÊN",
                                true,
                                vec![format!("{target_name} chưa join game.")],
                            ),
                            false,
                        ),
                        TradeResult::BadAmount => TuTienOutput::card(
                            notice_spec(
                                "🤝 SỐ LƯỢNG KHÔNG HỢP LỆ",
                                true,
                                vec!["Số lượng giao dịch phải từ 1 trở lên.".to_string()],
                            ),
                            false,
                        ),
                        TradeResult::NotFound => TuTienOutput::card(
                            notice_spec(
                                "🤝 KHÔNG TÌM THẤY ĐỒ",
                                true,
                                vec![format!("Không có vật phẩm tên {item_query}.")],
                            ),
                            false,
                        ),
                    }
                }
                "pk" => {
                    let Some((target_uid, target_name)) = target_of(state, &args[1..]) else {
                        return TuTienOutput::card(
                            notice_spec(
                                "⚔️ CHƯA GHI TÊN ĐỐI THỦ",
                                true,
                                vec!["Gõ /tt pk @người để thách đấu (người đó phải đã join game).".to_string()],
                            ),
                            false,
                        );
                    };
                    match pk_fight(state, thread_id, uid, name, &target_uid, now_ms, roll) {
                        PkResult::Fought(f) => {
                            let me = state.get(thread_id, uid).expect("vừa PK phải có hồ sơ").clone();
                            let foe = state.get(thread_id, &target_uid).expect("đối thủ PK phải có hồ sơ").clone();
                            TuTienOutput::card(pk_spec(&f, &me, &foe, true), true)
                        }
                        PkResult::Cooldown { remaining_ms } => TuTienOutput::card(
                            cooldown_notice("⚔️ ĐANG HỒI SỨC", "Vừa thách đấu xong, đang hồi sức", remaining_ms, true),
                            false,
                        ),
                        PkResult::SelfPk => TuTienOutput::card(
                            notice_spec(
                                "⚔️ KHÔNG TỰ ĐÁNH MÌNH",
                                true,
                                vec!["Không PK với chính mình được.".to_string()],
                            ),
                            false,
                        ),
                        PkResult::TargetNotJoined => TuTienOutput::card(
                            notice_spec(
                                "⚔️ NGƯỜI ĐÓ CHƯA TU TIÊN",
                                true,
                                vec![format!("{target_name} chưa join game — bảo họ gõ /tt hoso trước.")],
                            ),
                            false,
                        ),
                    }
                }
                _ => {
                    // "bxh" — bảng xếp hạng nhóm.
                    let kind_arg = args.get(1).map(|a| a.to_lowercase()).unwrap_or_default();
                    let kind = match kind_arg.as_str() {
                        "" | "lc" => BxhKind::Lc,
                        "lt" | "linhthach" => BxhKind::Lt,
                        "vip" | "daohanh" => BxhKind::Vip,
                        _ => {
                            return TuTienOutput::card(
                                notice_spec(
                                    "🏆 BXH KHÔNG HỢP LỆ",
                                    true,
                                    vec!["Gõ /tt bxh [lc|lt|vip] — lc = lực chiến, lt = Linh Thạch, vip = đạo hạnh.".to_string()],
                                ),
                                false,
                            );
                        }
                    };
                    let entries = bxh_ranking(state, thread_id, kind);
                    if entries.is_empty() {
                        return TuTienOutput::card(
                            notice_spec(
                                "🏆 CHƯA CÓ ĐẠO HỮU",
                                true,
                                vec!["Trong nhóm chưa có ai tu tiên — gõ /tt hoso để bắt đầu.".to_string()],
                            ),
                            false,
                        );
                    }
                    let me_rank = bxh_rank_of(state, thread_id, kind, uid);
                    TuTienOutput::card(bxh_spec(kind, &entries, me_rank, true), false)
                }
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
        _ => TuTienOutput::card(menu_spec(
                game_on,
                state.player_count(thread_id),
                state.is_boss_auto(thread_id),
                state.is_tm_auto(thread_id),
            ), false),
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
        // GĐ4: bxh/shop giờ là từ khóa gõ ngắn (xem go_ngan_nhan_tu_khoa_gd4).
        assert!(is_tutien_short_message(&st, "g1", "u1", "bxh"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "shop"));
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
        // GĐ4: bxh/shop giờ là từ khóa gõ ngắn (xem go_ngan_nhan_tu_khoa_gd4).
        assert!(is_tutien_short_message(&st, "g1", "u1", "bxh"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "shop"));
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

    // ── GĐ3 ──────────────────────────────────────────────────────────────

    fn give_lt(st: &mut TuTienState, thread: &str, uid: &str, lt: i64) {
        st.get_or_create(thread, uid, "Tester").linh_thach += lt;
    }

    #[test]
    fn luc_chien_mo_rong_vu_khi_cuong_hoa_pet() {
        // Gốc GĐ2 không đổi; đồ đạc/pet cộng thêm vào tổng.
        assert_eq!(power_of_full(1, 0, 1), 100);
        assert_eq!(power_of_gear(0, 0, 0), 0);
        assert_eq!(power_of_gear(1, 0, 0), 15);
        assert_eq!(power_of_gear(0, 1, 0), 10);
        assert_eq!(power_of_gear(0, 0, 1), 20);
        assert_eq!(power_of_gear(0, 0, 2), 30);
        assert_eq!(power_of_gear(2, 3, 4), 30 + 30 + 50);
        assert_eq!(power_of_total(1, 0, 1, 2, 3, 4), 100 + 30 + 30 + 50);
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        let p = st.get_or_create("g1", "u1", "Tester");
        assert_eq!(p.power(), 100);
        p.weapon_level = 1;
        p.enhance_level = 2;
        p.pet = Some(PetState { name: "Tiểu Hỏa Hồ".to_string(), element: LinhCan::Hoa, level: 3 });
        assert_eq!(p.power(), 100 + 15 + 20 + 40);
    }

    #[test]
    fn luyen_thanh_duoc_dan_that_bai_mat_lt_va_cooldown() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Chưa đủ 50 LT → báo thiếu, không trừ.
        let r = luyen_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        assert!(matches!(r, LuyenResult::NotEnough { need: 50, have: 0 }));
        give_lt(&mut st, "g1", "u1", 200);
        // roll 0.0 < 57% (cấp 1: 55% + 2%) → thành công, +1 đan, -50 LT.
        let r = luyen_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        assert!(matches!(r, LuyenResult::Success { pills: 1, cost: 50, .. }));
        assert_eq!(st.get("g1", "u1").unwrap().pills, 1);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 150);
        // Luyện lại ngay → cooldown 10 phút.
        let r = luyen_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        match r {
            LuyenResult::Cooldown { remaining_ms } => {
                assert!(remaining_ms > LUYEN_COOLDOWN_MS - 60_000);
            }
            _ => panic!("phai bi cooldown luyen"),
        }
        // Hết 10 phút, roll 0.999 → thất bại: mất 50 LT, đan vẫn 1.
        let r = luyen_attempt(&mut st, "g1", "u1", "Tester", T0 + LUYEN_COOLDOWN_MS + 1, 0.999);
        assert!(matches!(r, LuyenResult::Fail { cost: 50, .. }));
        assert_eq!(st.get("g1", "u1").unwrap().pills, 1);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 100);
        assert!((luyen_success_chance(1) - 0.57).abs() < 1e-9);
        assert!(luyen_success_chance(100) <= 0.90);
    }

    #[test]
    fn an_het_dan_bao_loi_an_dan_cong_exp() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Chưa có đan → NoPills.
        assert!(matches!(eat_pill(&mut st, "g1", "u1", "Tester"), EatPillResult::NoPills));
        give_lt(&mut st, "g1", "u1", 50);
        let r = luyen_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        assert!(matches!(r, LuyenResult::Success { .. }));
        // Ăn 1 viên cấp 1 → +110 EXP (100 + 10×1), còn 0 viên.
        let r = eat_pill(&mut st, "g1", "u1", "Tester");
        match r {
            EatPillResult::Ate { exp, pills_left, leveled_up, new_level } => {
                assert_eq!((exp, pills_left), (110, 0));
                assert!(leveled_up);
                assert_eq!(new_level, 2);
            }
            _ => panic!("phai an duoc dan"),
        }
        assert_eq!(st.get("g1", "u1").unwrap().exp, 110);
        // Hết đan → lại NoPills.
        assert!(matches!(eat_pill(&mut st, "g1", "u1", "Tester"), EatPillResult::NoPills));
        assert_eq!(eat_pill_exp(9), 190);
    }

    #[test]
    fn duc_thanh_tang_cap_vu_khi_va_luc_chien_that_bai_giu_cap() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Chưa đủ 100 LT → thiếu.
        let r = duc_attempt(&mut st, "g1", "u1", "Tester", 0.0);
        assert!(matches!(r, DucResult::NotEnough { need: 100, have: 0 }));
        give_lt(&mut st, "g1", "u1", 500);
        // roll 0.0 < 90% → thành công: vũ khí 0→1, -100 LT, lực chiến 115.
        let r = duc_attempt(&mut st, "g1", "u1", "Tester", 0.0);
        match r {
            DucResult::Success { old_level, new_level, cost, power, .. } => {
                assert_eq!((old_level, new_level, cost, power), (0, 1, 100, 115));
            }
            _ => panic!("phai duc thanh cong"),
        }
        // Lần 2 giá 150 (100 + 50×1), roll 0.999 > 82% → thất bại, cấp giữ 1.
        let r = duc_attempt(&mut st, "g1", "u1", "Tester", 0.999);
        assert!(matches!(r, DucResult::Fail { level: 1, cost: 150, .. }));
        assert_eq!(st.get("g1", "u1").unwrap().weapon_level, 1);
        assert_eq!(st.get("g1", "u1").unwrap().power(), 115);
        assert!((duc_success_chance(0) - 0.90).abs() < 1e-9);
        assert!((duc_success_chance(1) - 0.82).abs() < 1e-9);
        assert_eq!(duc_cost(3), 250);
    }

    #[test]
    fn ch_thanh_tang_cap_that_bai_tu_cap_3_rot_1_cap_cooldown() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        give_lt(&mut st, "g1", "u1", 10_000);
        // Lên cấp 3 bằng 3 lần thành công (giá 80/120/160) — mỗi lần
        // cách nhau hơn cooldown 5 phút (ch thử nào cũng tốn lượt).
        for (i, expect) in [1u32, 2, 3].iter().enumerate() {
            let now = T0 + i as u64 * (CH_COOLDOWN_MS + 1);
            let r = ch_attempt(&mut st, "g1", "u1", "Tester", now, 0.0);
            match r {
                ChResult::Success { new_level, power, .. } => {
                    assert_eq!(new_level, *expect);
                    assert_eq!(power, 100 + *expect as i64 * 10);
                }
                _ => panic!("phai cuong hoa thanh cong len cap {expect}"),
            }
        }
        assert_eq!(st.get("g1", "u1").unwrap().enhance_level, 3);
        // Thất bại ở cấp 3 (giá 200, tỉ lệ 64%) → RỚT xuống cấp 2.
        let r = ch_attempt(&mut st, "g1", "u1", "Tester", T0 + 3 * (CH_COOLDOWN_MS + 1), 0.999);
        match r {
            ChResult::Fail { old_level, new_level, dropped, cost, .. } => {
                assert_eq!((old_level, new_level, dropped, cost), (3, 2, true, 200));
            }
            _ => panic!("phai cuong hoa that bai rot cap"),
        }
        assert_eq!(st.get("g1", "u1").unwrap().power(), 120);
        // Cường hóa lại ngay → cooldown 5 phút.
        let r = ch_attempt(&mut st, "g1", "u1", "Tester", T0 + 3 * (CH_COOLDOWN_MS + 1) + 1, 0.0);
        assert!(matches!(r, ChResult::Cooldown { .. }));
        // Thất bại ở cấp 2 → KHÔNG rớt (dưới cấp 3 giữ nguyên).
        let r = ch_attempt(&mut st, "g1", "u1", "Tester", T0 + 4 * (CH_COOLDOWN_MS + 1), 0.999);
        match r {
            ChResult::Fail { old_level, new_level, dropped, .. } => {
                assert_eq!((old_level, new_level, dropped), (2, 2, false));
            }
            _ => panic!("phai that bai khong rot"),
        }
        assert!((ch_success_chance(0) - 0.85).abs() < 1e-9);
        assert!((ch_success_chance(3) - 0.64).abs() < 1e-9);
        assert_eq!(ch_cost(2), 160);
    }

    #[test]
    fn pet_nhan_lan_dau_theo_linh_can_cho_an_len_cap() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Linh Căn Hỏa (đặt sẵn) → pet hệ Hỏa, tên xoay theo roll.
        let p = st.get_or_create("g1", "u1", "Tester");
        p.linh_can = LinhCan::Hoa;
        p.dao_hieu = "Liệt Hỏa Tiên".to_string();
        // roll 0.0 → idx 0 → "Tiểu Hỏa Hồ".
        let r = pet_action(&mut st, "g1", "u1", "Tester", 0.0);
        match r {
            PetResult::Adopted { name, element, level } => {
                assert_eq!(name, "Tiểu Hỏa Hồ");
                assert_eq!(element, LinhCan::Hoa);
                assert_eq!(level, 1);
            }
            _ => panic!("lan dau phai nhan pet"),
        }
        assert_eq!(st.get("g1", "u1").unwrap().power(), 120);
        // Cho ăn lần 1: giá 20 LT (20×cấp 1) → pet cấp 2, lực chiến 130.
        give_lt(&mut st, "g1", "u1", 100);
        let r = pet_action(&mut st, "g1", "u1", "Tester", 0.0);
        match r {
            PetResult::Fed { name, level, cost, power } => {
                assert_eq!(name, "Tiểu Hỏa Hồ");
                assert_eq!((level, cost, power), (2, 20, 130));
            }
            _ => panic!("phai cho pet an duoc"),
        }
        // Cho ăn khi hết LT → thiếu (giá lần này 40 LT).
        let p = st.get_or_create("g1", "u1", "Tester");
        p.linh_thach = 10;
        let r = pet_action(&mut st, "g1", "u1", "Tester", 0.0);
        assert!(matches!(r, PetResult::NotEnough { need: 40, have: 10 }));
        assert_eq!(pet_name_for(LinhCan::Kim, 1), "Bạch Kim Lang");
        assert_eq!(pet_skill_for(LinhCan::Hoa), "Hỏa Cầu Thuật — gây sát thương lửa lớn");
        assert_eq!(pet_feed_cost(3), 60);
    }

    #[test]
    fn pb_thang_len_lan_qua_thua_cooldown_30_phut() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // roll 0.0 < 50% (lực chiến 100 = độ khó 100) → thắng lần 1:
        // +80 EXP +50 LT, qua 1.
        let r = pb_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        match r {
            PbResult::Fought(f) => {
                assert!(f.win);
                assert_eq!((f.clears_fought, f.new_clears, f.exp, f.lt), (0, 1, 80, 50));
            }
            _ => panic!("phai vao pb duoc"),
        }
        // Vào lại ngay → cooldown 30 phút.
        let r = pb_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.0);
        assert!(matches!(r, PbResult::Cooldown { .. }));
        // Hết 30 phút, roll 0.999 → thua lần 2: +5 EXP, số lần qua vẫn 1.
        let r = pb_attempt(&mut st, "g1", "u1", "Tester", T0 + PB_COOLDOWN_MS + 1, 0.999);
        match r {
            PbResult::Fought(f) => {
                assert!(!f.win);
                assert_eq!((f.new_clears, f.exp, f.lt), (1, 5, 0));
            }
            _ => panic!("phai vao pb duoc"),
        }
        assert_eq!(pb_difficulty(0), 100);
        assert_eq!(pb_difficulty(3), 280);
        assert_eq!(pb_reward(2), (120, 80));
        assert!((pb_win_chance(100, 0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn thap_thang_len_tang_thua_o_lai_tang_cooldown_5_phut() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Tầng 1: lực chiến 100 vs khó 80 → tỉ lệ ~53%, roll 0.0 thắng:
        // +70 EXP +50 LT, lên tầng 2.
        let r = thap_attempt(&mut st, "g1", "u1", "Tester", T0, 0.0);
        match r {
            ThapResult::Fought(f) => {
                assert!(f.win);
                assert_eq!((f.floor_fought, f.new_floor, f.exp, f.lt), (1, 2, 70, 50));
            }
            _ => panic!("phai leo thap duoc"),
        }
        // Thắng leo tiếp ngay được (không cooldown): tầng 2, roll 0.999 thua.
        let r = thap_attempt(&mut st, "g1", "u1", "Tester", T0 + 1_000, 0.999);
        match r {
            ThapResult::Fought(f) => {
                assert!(!f.win);
                assert_eq!((f.floor_fought, f.new_floor, f.exp), (2, 2, 5));
            }
            _ => panic!("phai leo thap duoc"),
        }
        // Leo lại ngay → cooldown 5 phút.
        let r = thap_attempt(&mut st, "g1", "u1", "Tester", T0 + 2_000, 0.0);
        assert!(matches!(r, ThapResult::Cooldown { .. }));
        // Hết 5 phút → leo lại được, thắng lên tầng 3 (+80 EXP +60 LT).
        let r = thap_attempt(&mut st, "g1", "u1", "Tester", T0 + THAP_LOSE_COOLDOWN_MS + 2_000, 0.0);
        match r {
            ThapResult::Fought(f) => {
                assert!(f.win);
                assert_eq!((f.floor_fought, f.new_floor, f.exp, f.lt), (2, 3, 80, 60));
            }
            _ => panic!("phai leo thap duoc"),
        }
        assert_eq!(thap_difficulty(1), 80);
        assert_eq!(thap_difficulty(5), 280);
        assert_eq!(thap_reward(3), (90, 70));
    }

    #[test]
    fn sanboss_hp_chung_theo_nhom_ket_lieu_thuong_lon_hoi_sinh_1_gio() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // u1 đánh đầu tiên: boss mới xuất hiện (spawned), HP 1500.
        // Lực chiến 100, roll 0.5 → dmg = 100×1.0 + 20 = 120.
        let r = boss_attack(&mut st, "g1", "u1", "Tester", T0, 0.5);
        match r {
            BossResult::Hit(h) => {
                assert!(h.spawned);
                assert!(!h.killed);
                assert_eq!(h.boss_name, "Cửu Vĩ Thiên Hồ");
                assert_eq!((h.damage, h.hp_now, h.hp_max), (120, 1380, 1500));
                assert_eq!((h.exp, h.lt), (6, 12));
            }
            _ => panic!("phai danh boss duoc"),
        }
        // u2 đánh cùng boss: HP chung tiếp tục giảm (không phải boss mới).
        let r = boss_attack(&mut st, "g1", "u2", "Tester2", T0 + 1_000, 0.5);
        match r {
            BossResult::Hit(h) => {
                assert!(!h.spawned);
                assert_eq!((h.damage, h.hp_now), (120, 1260));
            }
            _ => panic!("phai danh boss duoc"),
        }
        // Đánh tiếp tới khi hạ: mỗi đòn 120 dmg, cần 11 đòn nữa (1260/120).
        // Cho u1 đánh 10 đòn → HP còn 60; đòn 11 kết liễu.
        for _ in 0..10 {
            let r = boss_attack(&mut st, "g1", "u1", "Tester", T0 + 2_000, 0.5);
            assert!(matches!(r, BossResult::Hit(_)));
        }
        assert_eq!(st.bosses.get("g1").unwrap().hp_now, 60);
        let r = boss_attack(&mut st, "g1", "u1", "Tester", T0 + 3_000, 0.5);
        match r {
            BossResult::Hit(h) => {
                assert!(h.killed);
                assert!(h.killer_reward);
                assert_eq!(h.hp_now, 0);
                // Kết liễu: thưởng đòn (6 EXP/12 LT) + thưởng kết liễu (300/500).
                assert_eq!((h.exp, h.lt), (306, 512));
                // u2 tham gia trước đó → được thưởng nhỏ.
                assert_eq!(h.participants_rewarded, 1);
            }
            _ => panic!("phai ket lieu duoc boss"),
        }
        let u2 = st.get("g1", "u2").unwrap();
        // u2: 1 đòn (6 EXP/12 LT) + thưởng tham gia (50/100).
        assert_eq!((u2.exp, u2.linh_thach), (56, 112));
        // Đánh ngay sau khi hạ → chờ hồi sinh 1 giờ.
        let r = boss_attack(&mut st, "g1", "u1", "Tester", T0 + 4_000, 0.5);
        match r {
            BossResult::Waiting { remaining_ms } => {
                assert!(remaining_ms > BOSS_RESPAWN_MS - 60_000);
            }
            _ => panic!("phai cho boss hoi sinh"),
        }
        // Sau 1 giờ: boss mới xuất hiện (boss 2, HP 2000, tên xoay).
        // u1 lúc này đã lên cấp 3 nhờ EXP săn boss (lực chiến 200)
        // nên đòn này gây 220 sát thương (200×1.0 + 20).
        let r = boss_attack(&mut st, "g1", "u1", "Tester", T0 + BOSS_RESPAWN_MS + 4_000, 0.5);
        match r {
            BossResult::Hit(h) => {
                assert!(h.spawned);
                assert_eq!(h.boss_name, "Huyết Ma Lão Tổ");
                assert_eq!((h.damage, h.hp_max, h.hp_now), (220, 2000, 1780));
            }
            _ => panic!("boss moi phai xuat hien"),
        }
        assert_eq!(boss_max_hp(1), 1500);
        assert_eq!(boss_max_hp(3), 2500);
        assert_eq!(boss_damage(100, 0.5), 120);
        assert!(boss_damage(0, 0.0) >= 10);
    }

    // ── GĐ5 ──────────────────────────────────────────────────────────────

    /// Chủ nhật 2026-12-06 20:00 giờ Sài Gòn (đã verify bằng `date`).
    const SUN_20H: u64 = 1_796_562_000_000;

    /// 2 tông trong g1: Thanh Vân (u1 nhiều EXP → lực chiến cao) và
    /// Hắc Long (u2 mới chơi) — để test đại chiến.
    fn two_sects(st: &mut TuTienState) {
        give_lt(st, "g1", "u1", 5_000);
        give_lt(st, "g1", "u2", 5_000);
        st.get_or_create("g1", "u1", "An").exp = 50_000;
        assert!(matches!(
            tm_create(st, "g1", "u1", "An", "Thanh Van"),
            SectCreateResult::Created
        ));
        assert!(matches!(
            tm_create(st, "g1", "u2", "Binh", "Hac Long"),
            SectCreateResult::Created
        ));
    }

    #[test]
    fn boss_auto_lich_hp_khong_spawn_chong() {
        // Game TẮT → không spawn.
        let mut st = TuTienState::default();
        st.set_boss_auto("g1", true);
        assert!(boss_auto_spawn(&mut st, "g1", T0).is_none());
        // Game BẬT nhưng auto TẮT → không spawn.
        st.set_enabled("g1", true);
        st.set_boss_auto("g1", false);
        assert!(boss_auto_spawn(&mut st, "g1", T0).is_none());
        // Bật auto → spawn ngay lần đầu (last = 0): boss 1, HP 1500.
        st.set_boss_auto("g1", true);
        let sp = boss_auto_spawn(&mut st, "g1", T0).expect("phai spawn");
        assert_eq!((sp.name.as_str(), sp.spawn_index, sp.hp_max), ("Cửu Vĩ Thiên Hồ", 1, 1500));
        assert_eq!(boss_max_hp(2), 2000);
        // Tick ngay sau → boss đang sống, không spawn chồng.
        assert!(boss_auto_spawn(&mut st, "g1", T0 + 60_000).is_none());
        // Boss đã chết, giờ hồi sinh đã qua, nhưng chưa đủ 6 giờ kể từ
        // lần spawn tự động trước → không spawn.
        {
            let b = st.bosses.get_mut("g1").unwrap();
            b.respawn_at_ms = T0 + 1_000;
        }
        assert!(boss_auto_spawn(&mut st, "g1", T0 + 2_000).is_none());
        // Đủ 6 giờ → spawn boss 2, HP 2000, tên xoay.
        let sp = boss_auto_spawn(&mut st, "g1", T0 + BOSS_AUTO_INTERVAL_MS + 1)
            .expect("phai spawn boss 2");
        assert_eq!((sp.name.as_str(), sp.spawn_index, sp.hp_max), ("Huyết Ma Lão Tổ", 2, 2000));
    }

    #[test]
    fn boss_on_off_phan_quyen_va_menu_hien_trang_thai_that() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Không quyền → thẻ báo không quyền, cờ không đổi.
        let out = handle_command(&mut st, input("g1", "u1", &["boss", "on"], false, T0));
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        assert!(!out.changed);
        assert!(!st.is_boss_auto("g1"));
        // Có quyền → bật, menu hiện BẬT + spec bossAuto=true.
        let out = run(&mut st, "g1", "admin", &["boss", "on"], T0);
        assert!(out.changed);
        assert!(st.is_boss_auto("g1"));
        let out = run(&mut st, "g1", "admin", &[], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["bossAuto"], true);
                assert_eq!(spec["rows"][1]["value"], "BẬT");
            }
            _ => panic!("menu phai ra the"),
        }
        // Bật lại → không đổi.
        let out = run(&mut st, "g1", "admin", &["boss", "on"], T0);
        assert!(!out.changed);
        // Tắt.
        let out = run(&mut st, "g1", "admin", &["boss", "off"], T0);
        assert!(out.changed && !st.is_boss_auto("g1"));
        // Xem trạng thái boss khi chưa có boss → thẻ, không đổi state.
        let out = run(&mut st, "g1", "admin", &["boss"], T0);
        assert!(!out.changed);
        assert!(matches!(out.reply, TuTienReply::Card(_)));
    }

    #[test]
    fn tm_war_diem_theo_luc_chien_thuong_va_chi_1_tran_tuan() {
        // Giờ: Chủ nhật 2026-12-06 20:00 Sài Gòn.
        assert_eq!(saigon_parts(SUN_20H), (0, 20, 0));
        assert_eq!(saigon_date(SUN_20H), "2026-12-06");
        assert!(tm_war_due(SUN_20H, None));
        assert!(!tm_war_due(SUN_20H + 5 * 60_000, None)); // 20:05 hết cửa sổ
        assert!(!tm_war_due(SUN_20H - 60_000, None)); // 19:59 chưa tới
        assert!(!tm_war_due(SUN_20H + DAY, None)); // Thứ 2 không đánh

        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        st.set_tm_auto("g1", true);
        // Chưa đủ 2 tông → không đánh.
        assert!(tm_war_fight(&mut st, "g1", SUN_20H).is_none());
        two_sects(&mut st);
        let power_a = sect_power(&st, "g1", st.find_sect("g1", "Thanh Van").unwrap());
        let power_b = sect_power(&st, "g1", st.find_sect("g1", "Hac Long").unwrap());
        assert!(power_a > power_b);
        let (exp1, lt1) = (st.get("g1", "u1").unwrap().exp, st.get("g1", "u1").unwrap().linh_thach);
        let (exp2, lt2) = (st.get("g1", "u2").unwrap().exp, st.get("g1", "u2").unwrap().linh_thach);
        let war = tm_war_fight(&mut st, "g1", SUN_20H).expect("phai danh");
        assert_eq!(war.winner, "Thanh Van");
        assert_eq!((war.score_a, war.score_b), (power_a, power_b));
        assert_eq!((war.winners_rewarded, war.losers_rewarded), (1, 1));
        // Thắng +200 EXP +300 LT; thua +50 EXP +100 LT.
        assert_eq!(st.get("g1", "u1").unwrap().exp, exp1 + TM_WAR_EXP_WIN);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, lt1 + TM_WAR_LT_WIN);
        assert_eq!(st.get("g1", "u2").unwrap().exp, exp2 + TM_WAR_EXP_LOSE);
        assert_eq!(st.get("g1", "u2").unwrap().linh_thach, lt2 + TM_WAR_LT_LOSE);
        // Cùng tuần đánh lại → không đánh nữa (tick 20:01 cũng không).
        assert!(tm_war_fight(&mut st, "g1", SUN_20H + 60_000).is_none());
        assert!(!tm_war_due(SUN_20H + 60_000, st.tm_war_last_date.get("g1").map(|s| s.as_str())));
        // Tuần sau (Chủ nhật 2026-12-13 20:00) lại đánh được.
        assert!(tm_war_due(SUN_20H + 7 * DAY, None));
        let war2 = tm_war_fight(&mut st, "g1", SUN_20H + 7 * DAY).expect("tuan sau phai danh");
        assert_eq!(war2.winner, "Thanh Van");
        // Auto TẮT → không đánh dù tới giờ.
        st.set_tm_auto("g1", false);
        assert!(tm_war_fight(&mut st, "g1", SUN_20H + 14 * DAY).is_none());
    }

    #[test]
    fn tm_auto_on_off_phan_quyen_va_menu() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Không quyền → chặn.
        let out = handle_command(&mut st, input("g1", "u1", &["tm", "auto", "on"], false, T0));
        assert!(!out.changed);
        assert!(!st.is_tm_auto("g1"));
        // Có quyền → bật; menu hiện BẬT.
        let out = run(&mut st, "g1", "admin", &["tm", "auto", "on"], T0);
        assert!(out.changed && st.is_tm_auto("g1"));
        let out = run(&mut st, "g1", "admin", &[], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["daiChien"], true);
                assert_eq!(spec["rows"][2]["value"], "BẬT");
            }
            _ => panic!("menu phai ra the"),
        }
        // Xem trạng thái không cần quyền.
        let out = handle_command(&mut st, input("g1", "u1", &["tm", "auto"], false, T0));
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        // Tắt.
        let out = run(&mut st, "g1", "admin", &["tm", "auto", "off"], T0);
        assert!(out.changed && !st.is_tm_auto("g1"));
    }

    #[test]
    fn reset_2_buoc_phan_quyen_chi_xoa_dung_nhom() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        st.set_enabled("g2", true);
        st.get_or_create("g1", "u1", "An").linh_thach = 100;
        st.get_or_create("g2", "u2", "Binh").linh_thach = 200;
        st.set_boss_auto("g1", true);
        st.set_boss_auto("g2", true);
        // Không quyền → bị chặn, không tạo pending, không xóa gì.
        let out = handle_command(&mut st, input("g1", "u1", &["reset"], false, T0));
        assert!(matches!(out.reply, TuTienReply::Card(_)));
        assert!(!out.changed);
        assert!(st.reset_pending.get("g1").is_none());
        assert!(st.get("g1", "u1").is_some());
        // Xác nhận khi chưa xin → không xóa.
        let out = run(&mut st, "g1", "admin", &["reset", "xacnhan"], T0);
        assert!(!out.changed);
        assert!(st.get("g1", "u1").is_some());
        // Xin reset → có pending.
        let out = run(&mut st, "g1", "admin", &["reset"], T0);
        assert!(out.changed);
        assert_eq!(st.reset_pending.get("g1").unwrap().uid, "admin");
        // Người khác xác nhận → không xóa.
        let out = handle_command(&mut st, input("g1", "u1", &["reset", "xacnhan"], true, T0));
        assert!(!out.changed);
        assert!(st.get("g1", "u1").is_some());
        // Quá hạn 5 phút → hết hạn, không xóa (pending bị dọn).
        let out = run(&mut st, "g1", "admin", &["reset", "xacnhan"], T0 + RESET_CONFIRM_WINDOW_MS + 1);
        assert!(out.changed);
        assert!(st.get("g1", "u1").is_some());
        assert!(st.reset_pending.get("g1").is_none());
        // Xin lại + xác nhận đúng người trong hạn → chỉ xóa nhóm g1.
        run(&mut st, "g1", "admin", &["reset"], T0);
        let out = run(&mut st, "g1", "admin", &["reset", "xacnhan"], T0 + 60_000);
        assert!(out.changed);
        assert!(st.get("g1", "u1").is_none());
        assert!(!st.is_boss_auto("g1"));
        // Nhóm g2 nguyên vẹn + game g1 vẫn BẬT (reset không tắt game).
        assert!(st.get("g2", "u2").is_some());
        assert!(st.is_boss_auto("g2"));
        assert!(st.is_enabled("g1"));
        // Xác nhận lần nữa → không có pending, không xóa thêm.
        let out = run(&mut st, "g1", "admin", &["reset", "xacnhan"], T0 + 120_000);
        assert!(!out.changed);
    }

    #[test]
    fn tick_boss_auto_va_tm_war_ra_the_dung_kind() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        st.set_boss_auto("g1", true);
        let (events, changed) = tutien_tick(&mut st, T0);
        assert!(changed);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].thread_id, "g1");
        assert_eq!(events[0].spec["kind"], "boss_spawn");
        assert_eq!(events[0].spec["data"]["name"], "Cửu Vĩ Thiên Hồ");
        // Tick ngay sau → không event (boss đang sống).
        let (events, changed) = tutien_tick(&mut st, T0 + 60_000);
        assert!(!changed && events.is_empty());
        // Nhóm không bật auto → không event.
        let mut st2 = TuTienState::default();
        st2.set_enabled("g2", true);
        let (events, changed) = tutien_tick(&mut st2, T0);
        assert!(!changed && events.is_empty());
        // Đại chiến qua tick: Chủ nhật 20:00 → thẻ daichien, tick sau im.
        let mut st3 = TuTienState::default();
        st3.set_enabled("g1", true);
        st3.set_tm_auto("g1", true);
        two_sects(&mut st3);
        let (events, changed) = tutien_tick(&mut st3, SUN_20H);
        assert!(changed);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].spec["kind"], "daichien");
        assert_eq!(events[0].spec["data"]["clan_a"], "Thanh Van");
        let (events, changed) = tutien_tick(&mut st3, SUN_20H + 60_000);
        assert!(!changed && events.is_empty());
    }

    #[test]
    fn tm_create_join_out_giai_tan_khi_tong_chu_roi() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // Chưa đủ 1000 LT → không lập được.
        let r = tm_create(&mut st, "g1", "u1", "Tester", "Thanh Van Tong");
        assert!(matches!(r, SectCreateResult::NotEnough { need: 1000, have: 0 }));
        give_lt(&mut st, "g1", "u1", 1500);
        // Lập tông: -1000 LT, u1 làm tông chủ, cấp 1, 1 thành viên.
        assert_eq!(tm_create(&mut st, "g1", "u1", "Tester", "Thanh Van Tong"), SectCreateResult::Created);
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 500);
        assert_eq!(st.get("g1", "u1").unwrap().sect.as_deref(), Some("Thanh Van Tong"));
        let sect = st.find_sect("g1", "thanh van tong").unwrap();
        assert_eq!(sect.leader_uid, "u1");
        assert_eq!((sect.level, sect.members.len()), (1, 1));
        // Trùng tên (không phân biệt hoa/thường) → NameTaken.
        give_lt(&mut st, "g1", "u2", 2000);
        assert_eq!(tm_create(&mut st, "g1", "u2", "Tester2", "THANH VAN TONG"), SectCreateResult::NameTaken);
        // Đã có tông rồi → không lập tông khác được.
        assert_eq!(tm_create(&mut st, "g1", "u1", "Tester", "Tong Khac"), SectCreateResult::AlreadyInSect);
        // Tên không hợp lệ → NameInvalid.
        assert_eq!(tm_create(&mut st, "g1", "u2", "Tester2", "Ten@@@"), SectCreateResult::NameInvalid);
        // u2 vào tông: 2 thành viên.
        assert_eq!(tm_join(&mut st, "g1", "u2", "Tester2", "Thanh Van Tong"), SectJoinResult::Joined);
        assert_eq!(st.find_sect("g1", "Thanh Van Tong").unwrap().members.len(), 2);
        assert_eq!(st.get("g1", "u2").unwrap().sect.as_deref(), Some("Thanh Van Tong"));
        // Vào tông không có → NotFound.
        assert_eq!(tm_join(&mut st, "g1", "u3", "Tester3", "Tong Ao"), SectJoinResult::NotFound);
        // u2 đã có tông → không vào tông khác được.
        assert_eq!(tm_join(&mut st, "g1", "u2", "Tester2", "Thanh Van Tong"), SectJoinResult::AlreadyInSect);
        // u2 rời tông thường: tông còn, u1 vẫn là tông chủ.
        assert_eq!(tm_out(&mut st, "g1", "u2"), SectOutResult::Left);
        assert!(st.get("g1", "u2").unwrap().sect.is_none());
        assert_eq!(st.find_sect("g1", "Thanh Van Tong").unwrap().members.len(), 1);
        // u2 vào lại, rồi tông chủ u1 rời → tông GIẢI TÁN, u2 cũng mất tông.
        assert_eq!(tm_join(&mut st, "g1", "u2", "Tester2", "Thanh Van Tong"), SectJoinResult::Joined);
        assert_eq!(tm_out(&mut st, "g1", "u1"), SectOutResult::Disbanded);
        assert!(st.find_sect("g1", "Thanh Van Tong").is_none());
        assert!(st.get("g1", "u1").unwrap().sect.is_none());
        assert!(st.get("g1", "u2").unwrap().sect.is_none());
        // Rời khi không có tông → NoSect.
        assert_eq!(tm_out(&mut st, "g1", "u1"), SectOutResult::NoSect);
        assert!(sect_name_valid("Thanh Van Tong").is_some());
        assert!(sect_name_valid("").is_none());
        assert!(sect_name_valid("Mot Cai Ten Rat La Dai Qua Muc").is_none());
    }

    #[test]
    fn go_ngan_nhan_du_9_tu_khoa_gd3() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        run(&mut st, "g1", "u1", &["join"], T0);
        assert!(st.short_mode("g1", "u1"));
        for kw in ["luyen", "duc", "an", "ch", "pet", "pb", "thap", "sanboss", "tm"] {
            assert!(is_tutien_short_message(&st, "g1", "u1", kw), "{kw} phai nhan");
            assert_eq!(parse_short_args(&st, "g1", "u1", kw).unwrap(), vec![kw.to_string()]);
        }
        // Gõ ngắn có args cũng nhận: "tm create ..." / "tm join ...".
        assert!(is_tutien_short_message(&st, "g1", "u1", "tm create Thanh Van"));
        assert_eq!(
            parse_short_args(&st, "g1", "u1", "tm create Thanh Van").unwrap(),
            vec!["tm".to_string(), "create".to_string(), "Thanh".to_string(), "Van".to_string()]
        );
        // GĐ4: bxh/shop giờ là từ khóa gõ ngắn (xem go_ngan_nhan_tu_khoa_gd4).
        assert!(is_tutien_short_message(&st, "g1", "u1", "bxh"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "shop"));
    }

    #[test]
    fn spec_the_gd3_dung_kind() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        // /tt luyen qua handle: đủ LT, thẻ kind "luyen" (thắng/thua đều ra thẻ).
        give_lt(&mut st, "g1", "u1", 1000);
        let out = run(&mut st, "g1", "u1", &["luyen"], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["kind"], "luyen");
                assert_eq!(spec["data"]["item"], "Tụ Khí Đan");
                // GĐ3 KHÔNG gửi GIF luyen-dan (mẫu w1/w2 đã bỏ hẳn).
                assert!(spec.get("gif").is_none());
            }
            TuTienReply::None => panic!("luyen phai ra the"),
        }
        // /tt an → thẻ notice (ăn được đan hay chưa có đan đều là notice).
        let out = run(&mut st, "g1", "u1", &["an"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "notice"),
            TuTienReply::None => panic!("an phai ra the"),
        }
        // /tt duc / ch / pet qua handle → thẻ kind đúng.
        let out = run(&mut st, "g1", "u1", &["duc"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "duc"),
            TuTienReply::None => panic!("duc phai ra the"),
        }
        let out = run(&mut st, "g1", "u1", &["ch"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "ch"),
            TuTienReply::None => panic!("ch phai ra the"),
        }
        let out = run(&mut st, "g1", "u1", &["pet"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "pet"),
            TuTienReply::None => panic!("pet phai ra the"),
        }
        // /tt pb / thap / sanboss → thẻ kind đúng (GĐ3 KHÔNG gửi GIF boss).
        let out = run(&mut st, "g1", "u1", &["pb"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "pb"),
            TuTienReply::None => panic!("pb phai ra the"),
        }
        let out = run(&mut st, "g1", "u1", &["thap"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "thap"),
            TuTienReply::None => panic!("thap phai ra the"),
        }
        let out = run(&mut st, "g1", "u1", &["sanboss"], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["kind"], "boss");
                assert!(spec.get("gif").is_none());
                assert_eq!(spec["data"]["name"], "Cửu Vĩ Thiên Hồ");
            }
            TuTienReply::None => panic!("sanboss phai ra the"),
        }
        // /tt tm trần khi chưa có tông → notice; create → thẻ tm.
        // (Nạp thêm LT vì luyen/duc/ch trước đó đã trừ một phần.)
        give_lt(&mut st, "g1", "u1", 2000);
        let out = run(&mut st, "g1", "u1", &["tm"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "notice"),
            TuTienReply::None => panic!("tm phai ra the"),
        }
        let out = run(&mut st, "g1", "u1", &["tm", "create", "Thanh", "Van", "Tong"], T0);
        match out.reply {
            TuTienReply::Card(spec) => {
                assert_eq!(spec["kind"], "tm");
                assert_eq!(spec["data"]["name"], "Thanh Van Tong");
                assert_eq!(spec["data"]["members"], 1);
            }
            TuTienReply::None => panic!("tm create phai ra the"),
        }
        // /tt tm trần khi đã có tông → thẻ tm.
        let out = run(&mut st, "g1", "u1", &["tm"], T0);
        match out.reply {
            TuTienReply::Card(spec) => assert_eq!(spec["kind"], "tm"),
            TuTienReply::None => panic!("tm phai ra the"),
        }
        // Game TẮT: toàn bộ lệnh GĐ3 im lặng.
        let mut st2 = TuTienState::default();
        for args in [
            &["luyen"][..],
            &["an"][..],
            &["duc"][..],
            &["ch"][..],
            &["pet"][..],
            &["pb"][..],
            &["thap"][..],
            &["sanboss"][..],
            &["tm"][..],
        ] {
            let out = run(&mut st2, "g1", "u1", args, T0);
            assert!(matches!(out.reply, TuTienReply::None), "{args:?} phai im khi game TAT");
        }
    }

    // ── GĐ4 ──────────────────────────────────────────────────────────

    fn card_kind(out: &TuTienOutput) -> String {
        match &out.reply {
            TuTienReply::Card(spec) => spec["kind"].as_str().unwrap_or("").to_string(),
            TuTienReply::None => panic!("mong doi the Card, nhan None"),
        }
    }

    fn two_players(st: &mut TuTienState) {
        st.set_enabled("g1", true);
        st.get_or_create("g1", "u1", "An").linh_thach = 10_000;
        st.get_or_create("g1", "u2", "Binh").linh_thach = 500;
    }

    #[test]
    fn catalog_tim_theo_ma_ten_khong_dau_gia_ban_nua_gia() {
        assert_eq!(find_item("kiem_sat").unwrap().name, "Kiếm Sắt");
        assert_eq!(find_item("Kiếm Sắt").unwrap().code, "kiem_sat");
        assert_eq!(find_item("kiem sat").unwrap().code, "kiem_sat");
        assert_eq!(find_item("KIEM_SAT").unwrap().code, "kiem_sat");
        assert_eq!(find_item("dan_tu_khi").unwrap().kind, ItemKind::Pill);
        assert_eq!(find_item("kiem_ma").unwrap().level, 12);
        assert!(find_item("khong_co").is_none());
        let sat = find_item("kiem_sat").unwrap();
        assert_eq!(sell_price(sat), 250);
        assert_eq!(weapon_power(sat), 45);
        // Hàng hiếm không bán ở shop thường.
        assert!(CHODEN_ITEMS.iter().any(|d| d.code == "kiem_ma"));
        assert!(!SHOP_ITEMS.iter().any(|d| d.code == "kiem_ma"));
    }

    #[test]
    fn choden_xoay_vong_theo_ngay_on_dinh_trong_ngay() {
        let d0 = choden_items_for_day(100);
        let d0b = choden_items_for_day(100);
        assert_eq!(d0.len(), d0b.len());
        assert!(d0.len() >= 3 && d0.len() <= 5);
        assert!(d0.iter().zip(d0b.iter()).all(|(a, b)| a.code == b.code));
        // Trong 30 ngày phải có ngày khác nhau (xoay vòng thật).
        let mut seen = std::collections::HashSet::new();
        for d in 100..130 {
            let codes: Vec<&str> = choden_items_for_day(d).iter().map(|i| i.code).collect();
            seen.insert(codes);
        }
        assert!(seen.len() > 1);
    }

    #[test]
    fn cp_ket_doi_2_chieu_huy_doi_giai_phong_ca_2() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        assert_eq!(
            cp_pair(&mut st, "g1", "u1", "An", "u2"),
            CpResult::Paired { partner_name: "Binh".to_string() }
        );
        assert_eq!(st.get("g1", "u1").unwrap().partner_name.as_deref(), Some("Binh"));
        assert_eq!(st.get("g1", "u2").unwrap().partner_name.as_deref(), Some("An"));
        // Đã có đôi thì không kết thêm.
        st.get_or_create("g1", "u3", "Chi");
        assert!(matches!(
            cp_pair(&mut st, "g1", "u1", "An", "u3"),
            CpResult::AlreadyPaired { .. }
        ));
        assert!(matches!(
            cp_pair(&mut st, "g1", "u3", "Chi", "u2"),
            CpResult::TargetHasPartner { .. }
        ));
        assert_eq!(cp_pair(&mut st, "g1", "u1", "An", "u1"), CpResult::SelfPair);
        assert_eq!(cp_pair(&mut st, "g1", "u1", "An", "u99"), CpResult::TargetNotJoined);
        // Hủy đôi: cả 2 đều độc thân lại.
        assert_eq!(cp_break(&mut st, "g1", "u1").as_deref(), Some("Binh"));
        assert!(st.get("g1", "u1").unwrap().partner_name.is_none());
        assert!(st.get("g1", "u2").unwrap().partner_name.is_none());
        assert_eq!(cp_break(&mut st, "g1", "u1"), None);
    }

    #[test]
    fn resolve_target_theo_ten_khong_dau_va_uid_so() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        st.get_or_create("g1", "u3", "Nguyễn Văn A");
        assert_eq!(
            resolve_target(&st, "g1", "@nguyen van a").unwrap(),
            ("u3".to_string(), "Nguyễn Văn A".to_string())
        );
        assert_eq!(
            resolve_target(&st, "g1", "Binh").unwrap(),
            ("u2".to_string(), "Binh".to_string())
        );
        // Uid Zalo thật là số: khớp thẳng theo uid.
        // ("u2" không phải số nên không khớp nhánh uid — tên cũng không
        // phải "u2", đó là uid test, không phải uid Zalo thật.)
        st.get_or_create("g1", "123456", "SoSau");
        assert_eq!(
            resolve_target(&st, "g1", "123456").unwrap(),
            ("123456".to_string(), "SoSau".to_string())
        );
        assert!(resolve_target(&st, "g1", "Khong Co").is_none());
        assert!(resolve_target(&st, "g1", "u99").is_none());
    }

    #[test]
    fn shop_mua_mac_ban_tron_vong_luc_chien() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        let base_power = st.get("g1", "u1").unwrap().power();
        // Mua Kiếm Sắt 500 LT.
        assert_eq!(
            buy_item(&mut st, "g1", "u1", "An", "kiem_sat", 1, false, T0),
            BuyResult::Bought { name: "Kiếm Sắt".to_string(), qty: 1, cost: 500, balance: 9500 }
        );
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 9_500);
        // Hàng hiếm không mua được ở shop thường.
        assert_eq!(
            buy_item(&mut st, "g1", "u1", "An", "kiem_ma", 1, false, T0),
            BuyResult::NotFound
        );
        // Không đủ tiền.
        assert!(matches!(
            buy_item(&mut st, "g1", "u2", "Binh", "thuong_long", 1, false, T0),
            BuyResult::NotEnough { .. }
        ));
        // Mặc Kiếm Sắt: +45 lực chiến.
        assert!(matches!(
            equip_item(&mut st, "g1", "u1", "An", "kiem_sat"),
            MacResult::Equipped { .. }
        ));
        assert_eq!(st.get("g1", "u1").unwrap().power(), base_power + 45);
        assert_eq!(st.get("g1", "u1").unwrap().equipped_weapon.as_deref(), Some("kiem_sat"));
        // Đang mặc thì không bán được.
        assert_eq!(
            sell_item(&mut st, "g1", "u1", "An", "kiem_sat", 1),
            BanResult::Equipped
        );
        // Mua + mặc Kiếm Bạc: Kiếm Sắt cũ về túi.
        assert!(matches!(
            buy_item(&mut st, "g1", "u1", "An", "kiem_bac", 1, false, T0),
            BuyResult::Bought { .. }
        ));
        let r = equip_item(&mut st, "g1", "u1", "An", "kiem_bac");
        assert!(matches!(r, MacResult::Equipped { old: Some(_), .. }));
        assert_eq!(st.get("g1", "u1").unwrap().power(), base_power + 75);
        assert_eq!(st.get("g1", "u1").unwrap().inventory.get("kiem_sat").copied(), Some(1));
        // Bán Kiếm Sắt cũ: +250 LT (1/2 giá mua).
        assert_eq!(
            sell_item(&mut st, "g1", "u1", "An", "kiem_sat", 1),
            BanResult::Sold { name: "Kiếm Sắt".to_string(), qty: 1, gained: 250 }
        );
        // Đan không mặc được; mua đan cộng vào pills.
        assert_eq!(
            equip_item(&mut st, "g1", "u1", "An", "dan_tu_khi"),
            MacResult::NotEquippable { name: "Tụ Khí Đan".to_string() }
        );
        assert!(matches!(
            buy_item(&mut st, "g1", "u1", "An", "dan_tu_khi", 2, false, T0),
            BuyResult::Bought { qty: 2, .. }
        ));
        assert_eq!(st.get("g1", "u1").unwrap().pills, 2);
        // Bán nhiều hơn số có → báo thiếu.
        assert_eq!(
            sell_item(&mut st, "g1", "u1", "An", "kiem_bac", 5),
            BanResult::Equipped
        );
        assert!(matches!(
            sell_item(&mut st, "g1", "u1", "An", "kiem_go", 1),
            BanResult::NotOwned
        ));
    }

    #[test]
    fn choden_chi_ban_hang_hom_nay() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        // Hàng hiếm rẻ nhất 12.000 LT — nạp thêm để mua được.
        give_lt(&mut st, "g1", "u1", 20_000);
        let today = choden_items_for_day(saigon_day_number(T0));
        assert!(!today.is_empty());
        let first = today[0];
        // Món trong danh sách hôm nay mua được.
        assert!(matches!(
            buy_item(&mut st, "g1", "u1", "An", first.code, 1, true, T0),
            BuyResult::Bought { .. }
        ));
        // Món hiếm khác ngày hôm nay không bán.
        let other = CHODEN_ITEMS.iter().find(|d| !today.iter().any(|t| t.code == d.code));
        if let Some(other) = other {
            assert_eq!(
                buy_item(&mut st, "g1", "u1", "An", other.code, 1, true, T0),
                BuyResult::NotInChoden
            );
        }
    }

    #[test]
    fn trade_do_va_linh_thach_2_chieu() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        buy_item(&mut st, "g1", "u1", "An", "kiem_sat", 2, false, T0);
        // Trade 1 Kiếm Sắt cho Binh.
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "kiem_sat", 1),
            TradeResult::Item { name: "Kiếm Sắt".to_string(), qty: 1 }
        );
        assert_eq!(st.get("g1", "u1").unwrap().inventory.get("kiem_sat").copied(), Some(1));
        assert_eq!(st.get("g1", "u2").unwrap().inventory.get("kiem_sat").copied(), Some(1));
        // Trade Linh Thạch 300.
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "lt", 300),
            TradeResult::Lt { amount: 300 }
        );
        assert_eq!(st.get("g1", "u1").unwrap().linh_thach, 10_000 - 1_000 - 300);
        assert_eq!(st.get("g1", "u2").unwrap().linh_thach, 500 + 300);
        // Trade nhiều hơn số có / nhiều tiền hơn số có.
        assert!(matches!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "kiem_sat", 5),
            TradeResult::NotEnoughQty { .. }
        ));
        assert!(matches!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "lt", 999_999),
            TradeResult::NotEnoughLt { .. }
        ));
        // Đồ đang mặc không trade được.
        equip_item(&mut st, "g1", "u1", "An", "kiem_sat");
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "kiem_sat", 1),
            TradeResult::Equipped
        );
        // Tự trade / người chưa join.
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u1", "lt", 1),
            TradeResult::SelfTrade
        );
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u99", "lt", 1),
            TradeResult::TargetNotJoined
        );
        assert_eq!(
            trade_give(&mut st, "g1", "u1", "An", "u2", "khong_co", 1),
            TradeResult::NotFound
        );
    }

    #[test]
    fn pk_thang_thua_theo_luc_chien_cooldown_5_phut() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        // An mạnh hơn hẳn (mua + mặc Thương Long, +150 LC).
        buy_item(&mut st, "g1", "u1", "An", "thuong_long", 1, false, T0);
        equip_item(&mut st, "g1", "u1", "An", "thuong_long");
        let foe_lt_before = st.get("g1", "u2").unwrap().linh_thach;
        // Roll 0.0 → chắc thắng (chance > 5%).
        match pk_fight(&mut st, "g1", "u1", "An", "u2", T0, 0.0) {
            PkResult::Fought(f) => {
                assert!(f.win);
                assert_eq!(f.exp, PK_WIN_EXP);
                assert_eq!(f.lt_gained, 100);
                assert_eq!(st.get("g1", "u2").unwrap().linh_thach, foe_lt_before - 100);
            }
            other => panic!("mong doi Fought thang, nhan {other:?}"),
        }
        // Trong cooldown 5 phút → bị chặn.
        assert!(matches!(
            pk_fight(&mut st, "g1", "u1", "An", "u2", T0 + 60_000, 0.0),
            PkResult::Cooldown { .. }
        ));
        // Hết cooldown, roll 0.99 → thua (chance < 95% vì chênh LC hữu hạn).
        match pk_fight(&mut st, "g1", "u1", "An", "u2", T0 + PK_COOLDOWN_MS + 1, 0.99) {
            PkResult::Fought(f) => {
                assert!(!f.win);
                assert_eq!(f.exp, PK_LOSE_EXP);
                assert_eq!(f.lt_gained, 0);
            }
            other => panic!("mong doi Fought thua, nhan {other:?}"),
        }
        // Tự PK / người chưa join.
        assert_eq!(
            pk_fight(&mut st, "g1", "u1", "An", "u1", T0 + 2 * PK_COOLDOWN_MS, 0.0),
            PkResult::SelfPk
        );
        assert_eq!(
            pk_fight(&mut st, "g1", "u1", "An", "u99", T0 + 2 * PK_COOLDOWN_MS, 0.0),
            PkResult::TargetNotJoined
        );
    }

    #[test]
    fn bxh_sap_xep_dung_top10_va_hang_cua_minh() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        for i in 0..12u32 {
            let uid = format!("u{i:02}");
            let p = st.get_or_create("g1", &uid, &format!("P{i:02}"));
            p.linh_thach = (i as i64) * 100;
            p.exp = (i as u64) * 1_000;
            // Mở hết cảnh giới để cấp không kẹt tầng 9 (chốt độ kiếp GĐ2).
            p.realms_unlocked = 10;
        }
        let lc = bxh_ranking(&st, "g1", BxhKind::Lc);
        assert_eq!(lc.len(), 10);
        assert_eq!(lc[0].name, "P11");
        assert!(lc.windows(2).all(|w| w[0].value >= w[1].value));
        let lt = bxh_ranking(&st, "g1", BxhKind::Lt);
        assert_eq!(lt[0].name, "P11");
        assert_eq!(lt[0].value, 1_100);
        let vip = bxh_ranking(&st, "g1", BxhKind::Vip);
        assert_eq!(vip[0].name, "P11");
        assert_eq!(bxh_rank_of(&st, "g1", BxhKind::Lt, "u00"), 12);
        assert_eq!(bxh_rank_of(&st, "g1", BxhKind::Lt, "u11"), 1);
        assert_eq!(bxh_rank_of(&st, "g1", BxhKind::Lt, "u99"), 0);
    }

    #[test]
    fn dispatch_gd4_ra_dung_kind_the_va_im_khi_game_tat() {
        let mut st = TuTienState::default();
        two_players(&mut st);
        // /tt shop trần → thẻ shop; mua bằng lệnh → thẻ notice.
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["shop"], T0)), "shop");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["shop", "mua", "kiem_sat"], T0)), "notice");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["choden"], T0)), "choden");
        // Túi trống → notice; có đồ → thẻ tui.
        assert_eq!(card_kind(&run(&mut st, "g1", "u2", &["tui"], T0)), "notice");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["tui"], T0)), "tui");
        // Mặc + bán qua dispatch.
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["mac", "kiem_sat"], T0)), "notice");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["ban", "kiem_sat"], T0)), "notice");
        // Soi bằng uid số (tránh trùng tên "Tester" của helper run).
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["soi", "Binh"], T0)), "hoso");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["soi", "u99"], T0)), "notice");
        // BXH 3 tiêu chí.
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["bxh"], T0)), "bxh");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["bxh", "lt"], T0)), "bxh");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["bxh", "vip"], T0)), "bxh");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["bxh", "sai"], T0)), "notice");
        // cp/pk qua dispatch (đích = uid số).
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["cp", "Binh"], T0)), "notice");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["cp", "huy"], T0)), "notice");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["pk", "Binh"], T0)), "pk");
        assert_eq!(card_kind(&run(&mut st, "g1", "u1", &["trade", "Binh", "lt", "50"], T0)), "notice");
        // Menu + hd đã liệt kê lệnh GĐ4.
        let menu = run(&mut st, "g1", "u1", &[], T0);
        match menu.reply {
            TuTienReply::Card(spec) => {
                let lines: Vec<String> = spec["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                assert!(lines.iter().any(|l| l.contains("/tt bxh")));
                assert!(lines.iter().any(|l| l.contains("/tt shop")));
            }
            TuTienReply::None => panic!("menu phai ra the"),
        }
        // Game TẮT: toàn bộ lệnh GĐ4 im lặng.
        let mut st2 = TuTienState::default();
        for args in [
            &["cp", "u2"][..],
            &["tui"][..],
            &["mac", "kiem_sat"][..],
            &["ban", "kiem_sat"][..],
            &["soi", "u2"][..],
            &["shop"][..],
            &["choden"][..],
            &["trade", "u2", "lt", "1"][..],
            &["pk", "u2"][..],
            &["bxh"][..],
        ] {
            let out = run(&mut st2, "g1", "u1", args, T0);
            assert!(matches!(out.reply, TuTienReply::None), "{args:?} phai im khi game TAT");
        }
    }

    #[test]
    fn go_ngan_nhan_tu_khoa_gd4() {
        let mut st = TuTienState::default();
        st.set_enabled("g1", true);
        run(&mut st, "g1", "u1", &["join"], T0);
        for kw in ["cp", "tui", "mac", "ban", "soi", "shop", "choden", "trade", "pk", "bxh"] {
            assert!(is_tutien_short_message(&st, "g1", "u1", kw), "{kw} phai la tu khoa go ngan");
        }
        assert!(is_tutien_short_message(&st, "g1", "u1", "bxh lt"));
        assert!(is_tutien_short_message(&st, "g1", "u1", "shop mua kiem_sat"));
    }
}
