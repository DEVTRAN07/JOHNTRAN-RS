//! Menu styles — lớp 1: token theme cho 6 mẫu menu của /style (xem style-spec.md).
//! Style 1 = Aurora hiện tại (mặc định; renderer cũ trong render.rs giữ nguyên).
//! Style 2–6 = 5 mẫu theo ảnh demo user gửi (~/workspace/menu-ideas/demo/thumb_menu_1..5.jpg):
//!   2 Classic Modern Grid · 3 Aurora Cyber HUD V2 · 4 Frosted Glass Welcome
//!   5 Pastel Neumorphic · 6 Starry Night Cyber Glass.
//! Các token FLAT_* vẫn phục vụ những renderer nội bộ được yêu cầu bằng `flat: true`;
//! chúng không còn là một lựa chọn menu riêng.
//! Lớp 2 (renderer) ở crates/canvas/src/render.rs đọc token qua `menu_style()`;
//! thêm mẫu mới chỉ cần thêm 1 nhánh ở đây + 1 hàm vẽ ở render.rs.

use crate::theme::Rgba;
use serde_json::Value;

pub const MENU_STYLE_COUNT: u8 = 6;
pub const MENU_STYLE_DEFAULT: u8 = 1;

// --- Token cố định "Aurora Flat" (dùng chung 4 họ card) -------------------
// Nền/panel phẳng, viền hairline trắng, màu chữ cố định theo vai trò
// (không gọi `randomize_text`); nhịp 2 font: sans đậm (tiêu đề/tên/giá
// trị) + JetBrains Mono nhúng sẵn (label/số/chip/mã/đồng hồ).
pub const FLAT_BG: &str = "#0a0f1a";
pub const FLAT_SURFACE: &str = "#101c2e";
pub const FLAT_SURFACE2: &str = "#16273f";
pub const FLAT_INK: &str = "#f4f9ff";
pub const FLAT_INK2: &str = "#c7d6e8";
/// Màu chữ mờ/meta — MỚI: Aurora cũ dùng chung 1 màu cho ink2 + mute.
pub const FLAT_MUTE: &str = "#8fa3b8";
pub const FLAT_ACCENT: &str = "#62dcff";
pub const FLAT_GOLD: &str = "#f3c46b";
pub const FLAT_GREEN: &str = "#3ddc97";

// --- Palette accent cho thẻ rank (port mẫu 1, discord-card-canvas) --------
// Mẫu rank có 2 biến thể màu (xanh/cam) cùng 1 bố cục — chỉ đổi màu
// accent. Mặc định live là Cyan (#62dcff = FLAT_ACCENT); Orange là biến
// thể cam của mẫu (#ff9f43). Không có cơ chế chọn palette theo nhóm sẵn
// sạch (GroupStyle chỉ có menu_style/tb_style) nên palette đi theo spec
// JSON (`"palette": "orange"`, thiếu → Cyan) + 1 hằng call-site ở router
// (`RANK_CARD_PALETTE`) — xem `render_rank_card` trong render.rs.
pub const RANK_PALETTE_ORANGE_HEX: &str = "#ff9f43";

/// Palette accent của thẻ rank — chỉ đổi màu accent, giữ nguyên bố cục.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RankPalette {
    /// Mặc định live: xanh cyan #62dcff (cùng FLAT_ACCENT).
    Cyan,
    /// Biến thể cam của mẫu 1: #ff9f43.
    Orange,
}

impl RankPalette {
    /// Đọc từ spec JSON: `"palette": "orange"` → Orange, còn lại → Cyan.
    pub fn from_spec(spec: &Value) -> Self {
        match spec.get("palette").and_then(|v| v.as_str()) {
            Some(s) if s.eq_ignore_ascii_case("orange") => RankPalette::Orange,
            _ => RankPalette::Cyan,
        }
    }

    /// Mã hex của màu accent theo palette.
    pub fn accent_hex(self) -> &'static str {
        match self {
            RankPalette::Cyan => FLAT_ACCENT,
            RankPalette::Orange => RANK_PALETTE_ORANGE_HEX,
        }
    }

    /// Tên palette để nhét vào spec JSON (`"palette": ...`).
    pub fn as_spec_str(self) -> &'static str {
        match self {
            RankPalette::Cyan => "cyan",
            RankPalette::Orange => "orange",
        }
    }
}

/// Viền hairline trắng 0.08 — thay viền cyan 0.20–0.54 của Aurora cũ.
pub fn flat_hairline() -> Rgba {
    Rgba(255, 255, 255, 0.08)
}

/// Bật biến thể Flat chỉ khi renderer được yêu cầu rõ bằng `"flat": true`.
/// Không còn suy ra Flat từ một số menuStyle; mẫu menu chỉ gồm 1–6.
pub fn flat_enabled(spec: &Value) -> bool {
    spec.get("flat")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Nền của mẫu menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuBg {
    /// Nền Aurora hiện tại (photo nếu có, không thì gradient + glow + sao).
    Aurora,
    /// Navy đậm đặc + glow nhẹ (Classic Modern Grid) — ảnh theme làm
    /// nền nếu có, phủ voan navy mờ; không có ảnh thì nền cứng.
    Navy,
    /// Nền Aurora mạnh hơn, kính mờ HUD (Aurora Cyber HUD V2) — ảnh
    /// theme làm nền nếu có, quầng + gradient tối phủ lên; không có
    /// ảnh thì nền tối cứng.
    Hud,
    /// Photo làm mờ + kính mờ sáng (Frosted Glass Welcome).
    Frost,
    /// Gradient pastel sáng (Pastel Neumorphic) — ảnh theme làm nền
    /// nếu có, phủ gradient pastel mờ; không có ảnh thì gradient đục.
    Pastel,
    /// Gradient tím đậm + sao dày (Starry Night Cyber Glass) — ảnh
    /// theme làm nền nếu có, phủ gradient tím mờ; không có ảnh thì
    /// gradient đục.
    Starry,
}

/// Kiểu header của mẫu menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuHeader {
    /// Icon bot + JOHNTRAN-RS / DANH SÁCH TÍNH NĂNG + đồng hồ phải.
    Standard,
    /// Tiêu đề lớn "DANH SÁCH LỆNH" + số lệnh lớn vàng bên phải.
    BigTitle,
    /// "WELCOME" lớn căn giữa.
    Welcome,
    /// Như Standard nhưng chữ tối trên nền sáng.
    Light,
    /// Không có header trên — thông tin nằm ở sidebar trái.
    Sidebar,
}

/// Token của 1 mẫu menu (lớp 1). Màu tile/viền/chữ dùng trực tiếp khi vẽ.
#[derive(Clone)]
pub struct MenuStyle {
    pub id: u8,
    pub name: &'static str,
    /// Số cột lưới (style 6 dùng 1 cột danh sách ở vùng phải).
    pub cols: usize,
    /// Chiều cao 1 thẻ (px, WIDTH = 750 nên s(px) = px).
    pub card_h: f32,
    /// Khoảng cách giữa các thẻ.
    pub gap: f32,
    /// Bo góc thẻ.
    pub radius: f32,
    pub bg: MenuBg,
    pub header: MenuHeader,
    /// Màu nền thẻ.
    pub tile: Rgba,
    /// Màu viền thẻ.
    pub tile_stroke: Rgba,
    /// Màu chữ chính.
    pub ink: Rgba,
    /// Màu chữ phụ.
    pub mute: Rgba,
    /// Màu nhấn xoay vòng theo từng thẻ (viền trên / pill số lệnh).
    pub accent_cycle: &'static [&'static str],
    /// true = chữ sáng trên nền tối; false = chữ tối trên nền sáng.
    pub dark: bool,
}

/// Token của mẫu menu theo id (1–7); id lạ → Aurora (1).
pub fn menu_style(id: u8) -> MenuStyle {
    let id = if (1..=MENU_STYLE_COUNT).contains(&id) { id } else { MENU_STYLE_DEFAULT };
    match id {
        // 1 — Aurora hiện tại (mặc định). Token khớp render_menu_grid cũ.
        // Tên hiển thị "Aurora" để phân biệt với mẫu demo 2 cũng tên
        // "Aurora Cyber HUD V2" (xem style-spec.md: đánh số/tên chưa chốt hẳn).
        1 => MenuStyle {
            id: 1,
            name: "Aurora",
            cols: 3,
            card_h: 74.0,
            gap: 12.0,
            radius: 10.0,
            bg: MenuBg::Aurora,
            header: MenuHeader::Standard,
            tile: Rgba::from_hex("#0c2038", 0.72),
            tile_stroke: Rgba::from_hex("#62dcff", 0.20),
            ink: Rgba::from_hex("#f4f9ff", 1.0),
            mute: Rgba::from_hex("#a9bfd8", 1.0),
            accent_cycle: &["#62dcff"],
            dark: true,
        },
        // 2 — Classic Modern Grid (demo 1): navy đậm, viền trên màu xoay vòng.
        // Thẻ cần 106 cao: số/icon 22 + tên 44 + mô tả 60 + chip tag 76..92
        // + chân thẻ 94; 4 hàng × (106 + 12) = 472 + header 36 = vừa 527.
        2 => MenuStyle {
            id: 2,
            name: "Classic Modern Grid",
            cols: 3,
            card_h: 106.0,
            gap: 12.0,
            radius: 10.0,
            bg: MenuBg::Navy,
            header: MenuHeader::Standard,
            tile: Rgba::from_hex("#131c31", 1.0),
            tile_stroke: Rgba::from_hex("#ffffff", 0.07),
            ink: Rgba::from_hex("#f4f9ff", 1.0),
            mute: Rgba::from_hex("#93a5c4", 1.0),
            accent_cycle: &[
                "#ff8a3d", "#4da3ff", "#ff5c8a", "#9b6bff", "#2dd4bf", "#f5c542", "#62dcff",
                "#ff7188", "#54d6a0", "#b69cff",
            ],
            dark: true,
        },
        // 3 — Aurora Cyber HUD V2 (demo 2): TRANG DANH SÁCH MỤC, nền ảnh tối,
        // 2 cột × 5 hàng folder (icon + tên + pill số lệnh + mô tả + #NN
        // vàng + badge vai trò).
        3 => MenuStyle {
            id: 3,
            name: "Aurora Cyber HUD V2",
            cols: 2,
            card_h: 68.0,
            gap: 10.0,
            radius: 12.0,
            bg: MenuBg::Hud,
            header: MenuHeader::BigTitle,
            tile: Rgba::from_hex("#dfeaff", 0.07),
            tile_stroke: Rgba::from_hex("#ffffff", 0.14),
            ink: Rgba::from_hex("#f4f9ff", 1.0),
            mute: Rgba::from_hex("#a9bfd8", 1.0),
            accent_cycle: &["#62dcff", "#ffd166"],
            dark: true,
        },
        // 4 — Frosted Glass Welcome (demo 3): WELCOME + lưới 4 cột ô folder
        // kính mờ (tên + pill số lệnh + mô tả + badge vai trò), không pill số lệnh.
        4 => MenuStyle {
            id: 4,
            name: "Frosted Glass Welcome",
            cols: 4,
            card_h: 130.0,
            gap: 12.0,
            radius: 16.0,
            bg: MenuBg::Frost,
            header: MenuHeader::Welcome,
            tile: Rgba::from_hex("#ffffff", 0.32),
            tile_stroke: Rgba::from_hex("#ffffff", 0.55),
            ink: Rgba::from_hex("#23232e", 1.0),
            mute: Rgba::from_hex("#55555f", 1.0),
            accent_cycle: &[
                "#ff8a80", "#ffb74d", "#64b5f6", "#81c784", "#ba68c8", "#4db6ac", "#f06292",
                "#a1887f", "#90a4ae", "#e57373",
            ],
            dark: false,
        },
        // 5 — Pastel Neumorphic (demo 4): nền pastel sáng, thẻ trắng bo lớn,
        // lưới 4 cột ô folder (tên + pill số lệnh + mô tả + badge viền).
        5 => MenuStyle {
            id: 5,
            name: "Pastel Neumorphic",
            cols: 4,
            card_h: 130.0,
            gap: 12.0,
            radius: 18.0,
            bg: MenuBg::Pastel,
            header: MenuHeader::Light,
            tile: Rgba::from_hex("#ffffff", 0.94),
            tile_stroke: Rgba::from_hex("#ffffff", 0.90),
            ink: Rgba::from_hex("#23232b", 1.0),
            mute: Rgba::from_hex("#6d6d78", 1.0),
            accent_cycle: &[
                "#e07856", "#5b8def", "#e0567a", "#7a5cff", "#2fae8f", "#d9a441", "#62b6ff",
                "#e05c5c", "#3fbf7f", "#9b7bff",
            ],
            dark: false,
        },
        // 6 — Starry Night Cyber Glass (demo 5): sidebar trái + danh sách
        // 10 folder phải (10 hàng × (42 + 5.5) + header ≈ 527).
        _ => MenuStyle {
            id: 6,
            name: "Starry Night Cyber Glass",
            cols: 1,
            card_h: 42.0,
            gap: 5.5,
            radius: 10.0,
            bg: MenuBg::Starry,
            header: MenuHeader::Sidebar,
            tile: Rgba::from_hex("#ffffff", 0.05),
            tile_stroke: Rgba::from_hex("#b69cff", 0.16),
            ink: Rgba::from_hex("#f4f9ff", 1.0),
            mute: Rgba::from_hex("#a9bfd8", 1.0),
            accent_cycle: &["#54d6a0", "#f3c46b", "#62dcff"],
            dark: true,
        },
    }
}

/// Đọc id mẫu menu từ spec JSON (`"menuStyle": 1–6`); thiếu/sai → mặc định 1.
pub fn menu_style_id(spec: &Value) -> u8 {
    spec.get("menuStyle")
        .and_then(|v| v.as_u64())
        .map(|n| n as u8)
        .filter(|n| (1..=MENU_STYLE_COUNT).contains(n))
        .unwrap_or(MENU_STYLE_DEFAULT)
}

/// (id, tên hiển thị) của 6 mẫu menu — dùng cho thẻ picker /style.
pub fn menu_style_list() -> [(u8, &'static str); 6] {
    [
        (1, "Aurora"),
        (2, "Classic Modern Grid"),
        (3, "Aurora Cyber HUD V2"),
        (4, "Frosted Glass Welcome"),
        (5, "Pastel Neumorphic"),
        (6, "Starry Night Cyber Glass"),
    ]
}

/// (id, tên hiển thị) của 2 mẫu thông báo — dùng cho thẻ picker /style.
pub fn tb_style_list() -> [(u8, &'static str); 2] {
    [(1, "Thẻ RTF Hiện Đại"), (2, "Minimalist Capsule")]
}

pub const TB_STYLE_COUNT: u8 = 2;
pub const TB_STYLE_DEFAULT: u8 = 2;

/// Đọc id mẫu tb từ spec JSON (`"tbStyle": 1–2`); thiếu/sai → mặc định 2
/// (Minimalist Capsule, 1 dòng).
pub fn tb_style_id(spec: &Value) -> u8 {
    spec.get("tbStyle")
        .and_then(|v| v.as_u64())
        .map(|n| n as u8)
        .filter(|n| (1..=TB_STYLE_COUNT).contains(n))
        .unwrap_or(TB_STYLE_DEFAULT)
}
