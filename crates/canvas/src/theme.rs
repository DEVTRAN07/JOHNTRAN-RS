//! JOHNTRAN · Aurora Cyber — design system port từ core/canvas/theme.js +
//! core/canvas/brandTheme.js + core/canvas/themeBackgrounds.js.
//!
//! - WIDTH = 750 theo config.yml (canvas.width: 750 — Zalo gửi nguyên bản,
//!   không resize). S(px) = px ở cỡ này (DESIGN_WIDTH = 750).
//! - Màu thương hiệu cố định (brandTheme BRAND): accent #62dcff, nền
//!   #030914/#07182d/#102b4b, text #f4f9ff. Lệnh /theme chỉ đổi ẢNH NỀN,
//!   không đổi màu thương hiệu.
//! - Ảnh nền photo: 6 ảnh "Aurora Muse 01–06" trong thư mục theme/
//!   (hinh-nen-gai-xinh-sexy-*.jpg), tải khi cần, thiếu ảnh thì dùng
//!   gradient Aurora fallback như JS (không crash, không để trống).
//! - Đây là nơi DUY NHẤT định nghĩa thư viện ảnh nền + selection:
//!   `BACKGROUNDS` (kèm URL CDN), `read/write_selection`,
//!   `resolve_stored_selection`, `theme_dir`. Lệnh /theme
//!   (commands/src/themecmd.rs) gọi sang đây, không định nghĩa riêng.
//! - Không còn theme vàng cũ (default_palette / default_style đã xóa).
//!   Mọi renderer đều dùng aurora_palette() + paint_aurora_background_opts().

use fontdue::{Font, FontSettings};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Pixmap, Point,
    PremultipliedColorU8, RadialGradient, Rect, SpreadMode, Stroke, Transform,
};

pub const WIDTH: u32 = 750;
pub const DESIGN_WIDTH: u32 = 750;

/// S(px) của JS: round(px * WIDTH / DESIGN_WIDTH). Ở WIDTH = 750 thì = px.
#[inline]
pub fn s(px: f32) -> f32 {
    (px * WIDTH as f32 / DESIGN_WIDTH as f32).round()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub f32);

impl Rgba {
    pub fn from_hex(hex: &str, a: f32) -> Self {
        let h = hex.trim_start_matches('#');
        if h.len() != 6 {
            return Rgba(255, 255, 255, a);
        }
        let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(255);
        let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(255);
        let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(255);
        Rgba(r, g, b, a)
    }
    pub fn color(self) -> Color {
        Color::from_rgba8(self.0, self.1, self.2, (self.3.clamp(0.0, 1.0) * 255.0) as u8)
    }
    pub fn a(self, a: f32) -> Self {
        Rgba(self.0, self.1, self.2, a)
    }
}

/// Port JS mixHex(hex, target, amount): trộn hex về phía target.
pub fn mix_hex(hex: &str, target: &str, amount: f32) -> Rgba {
    let src = Rgba::from_hex(hex, 1.0);
    let dst = Rgba::from_hex(target, 1.0);
    let m = |a: u8, b: u8| (a as f32 * (1.0 - amount) + b as f32 * amount).round() as u8;
    Rgba(m(src.0, dst.0), m(src.1, dst.1), m(src.2, dst.2), 1.0)
}

#[derive(Clone)]
pub struct Palette {
    pub bg0: Rgba,
    pub bg1: Rgba,
    pub bg2: Rgba,
    pub ink: Rgba,
    pub ink2: Rgba,
    pub mute: Rgba,
    pub accent: Rgba,
    pub accent2: Rgba,
    pub green: Rgba,
    pub red: Rgba,
    pub gold: Rgba,
}

/// Palette thương hiệu JOHNTRAN · Aurora Cyber — y hệt JS core/canvas/brandTheme.js
/// (BRAND cố định; lệnh /theme chỉ đổi ảnh nền, không đổi màu thương hiệu).
pub fn aurora_palette() -> Palette {
    Palette {
        bg0: Rgba::from_hex("#030914", 1.0),
        bg1: Rgba::from_hex("#07182d", 1.0),
        bg2: Rgba::from_hex("#102b4b", 1.0),
        ink: Rgba::from_hex("#f4f9ff", 1.0),
        ink2: Rgba::from_hex("#a9bfd8", 1.0),
        mute: Rgba::from_hex("#a9bfd8", 1.0),
        accent: Rgba::from_hex("#62dcff", 1.0),
        accent2: mix_hex("#62dcff", "#ffffff", 0.30), // = #91e6ff
        green: Rgba::from_hex("#54d6a0", 1.0),
        red: Rgba::from_hex("#ff7188", 1.0),
        gold: Rgba::from_hex("#f3c46b", 1.0),
    }
}

/// Các màu của bảng Aurora dùng cho card/section (JS theme.js THEMES).
pub fn theme_accent(name: &str) -> Option<Rgba> {
    match name {
        "brand" => Some(Rgba::from_hex("#61d8f2", 1.0)),
        "success" => Some(Rgba::from_hex("#54d6a0", 1.0)),
        "error" => Some(Rgba::from_hex("#ff7188", 1.0)),
        "warn" => Some(Rgba::from_hex("#f3c46b", 1.0)),
        "music" => Some(Rgba::from_hex("#b69cff", 1.0)),
        "ai" => Some(Rgba::from_hex("#8cc7ff", 1.0)),
        _ => None,
    }
}

/// Port y hệt JS theme.js GLYPH_FALLBACK (sanitizeGlyphs). Chỉ thay thế theo
/// đúng bảng JS — không tự thêm (bản cũ thay "·"→"-", "➜"→">" là sai).
pub fn sanitize_glyphs(text: &str) -> String {
    let mut out = text.to_string();
    let map: &[(&str, &str)] = &[
        ("ᴶᴼᴴᴺ ᵀᴿᴬᴺ", "JOHN TRAN"),
        ("ᴶᴼᴴᴺ", "JOHN"),
        ("ᵀᴿᴬᴺ", "TRAN"),
        ("⌨️", "»"),
        ("⌨", "»"),
        ("🔗", "»"),
        ("📄", "»"),
        ("📡", "#"),
        ("📺", "▶"),
        ("❌", "×"),
        ("🚫", "×"),
        ("✖", "×"),
        ("❎", "×"),
        ("🎵", "♪"),
        ("🎧", "♫"),
        ("🎼", "♪"),
        ("❤️", "♥"),
        ("❤", "♥"),
        ("😽", "♥"),
        ("💔", "×"),
        ("👤", "o"),
        ("👥", "oo"),
        ("🙂", "o"),
        ("🔥", "*"),
        ("⭐", "★"),
        ("🌟", "★"),
        ("🏆", "★"),
        ("👑", "♛"),
        ("🔎", "?"),
        ("🔍", "?"),
        ("❓", "?"),
        ("❔", "?"),
        ("💡", "i"),
        ("ℹ️", "i"),
        ("⏳", "..."),
        ("⏰", "◷"),
        ("⏱", "◷"),
        ("🎯", ">"),
        ("👉", ">"),
        ("▶️", "▶"),
        ("◀️", "◀"),
        ("📌", "•"),
        ("📍", "•"),
        ("💰", "$"),
        ("💵", "$"),
        ("🎲", "?"),
        ("🃏", "?"),
        ("💬", "◌"),
        ("🗨️", "◌"),
        ("🖼️", "▣"),
        ("🖼", "▣"),
        ("🌐", "@"),
        ("📎", "♦"),
        ("🤖", "✦"),
        ("🧠", "✦"),
        ("✅", "✓"),
        ("✔️", "✓"),
        ("⚡", "!"),
    ];
    for (k, v) in map {
        out = out.replace(k, v);
    }
    out
}

/// Seed theo thời gian (xorshift64*), đổi mỗi lần render — dùng để
/// chọn màu chữ ngẫu nhiên (khôi phục 2026-12-05 theo yêu cầu user:
/// màu random phải thấy được trên card; port TEMPLATE 2026-12-04
/// đã làm màu cố định nên seed từng bị bỏ qua, nay dùng lại).
pub fn render_seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15);
    // xorshift64* — trộn nhanh, đủ cho mục đích chọn màu.
    let mut x = n ^ 0x2545f4914f6cdd1d;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545f4914f6cdd1d)
}

/// Bảng màu chữ ngẫu nhiên Aurora — 7 màu sáng, đọc tốt trên nền
/// tối #0a0f1a/#101c2e. Mỗi lần render chọn 3 màu khác nhau từ bảng
/// này theo seed (xem `random_text_colors`).
pub const RANDOM_TEXT_COLORS: [&str; 7] = [
    "#65e8ff", "#a1d9ff", "#8dffe8", "#c3a5ff", "#ffaddd", "#82b7ff", "#e6f7ff",
];

/// Bảng màu chữ TỐI (nền sáng) — mỗi lần render chọn 3 màu theo seed
/// từ bảng này (xem `random_text_colors_dark`); mọi màu đều đủ đậm
/// để đọc trên nền sáng.
pub const RANDOM_TEXT_COLORS_DARK: [&str; 7] = [
    "#1a56db", "#b91c1c", "#047857", "#6d28d9", "#b45309", "#0e7490", "#be185d",
];

/// 3 màu chữ cho 1 lần render: primary (chữ chính), secondary
/// (chữ phụ/mờ), accent (tiêu đề/label accent) — 3 màu KHÁC NHAU,
/// chọn theo seed từ bảng Aurora (xem `random_text_colors`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RandomTextColors {
    pub primary: Rgba,
    pub secondary: Rgba,
    pub accent: Rgba,
}

/// 1 bước xorshift64* — trộn seed để chọn màu (cùng họ với `render_seed`).
fn xorshift_step(mut x: u64) -> u64 {
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545f4914f6cdd1d)
}

/// Chọn 3 màu KHÁC NHAU từ `palette` theo seed (Fisher–Yates rút gọn
/// trên chỉ số). Xác định theo seed (cùng seed → cùng bộ 3), seed
/// khác nhau thường ra bộ 3 khác nhau — màu chữ random mỗi lần render
/// (user 2026-12-05 19:05), vẫn trong bảng màu Aurora cho phép.
/// `palette` phải có ít nhất 3 màu (bảng 7 màu dùng trong crate này).
fn pick_text_colors(seed: u64, palette: &[&str]) -> RandomTextColors {
    debug_assert!(palette.len() >= 3, "pick_text_colors cần bảng >= 3 màu");
    let n = palette.len();
    let mut idx: Vec<usize> = (0..n).collect();
    let mut x = seed ^ 0x9e3779b97f4a7c15;
    for i in 0..3 {
        x = xorshift_step(x);
        let j = i + (x % (n - i) as u64) as usize;
        idx.swap(i, j);
    }
    let at = |k: usize| palette[idx[k]];
    RandomTextColors {
        primary: Rgba::from_hex(at(0), 1.0),
        secondary: Rgba::from_hex(at(1), 1.0),
        accent: Rgba::from_hex(at(2), 1.0),
    }
}

/// 3 màu chữ ngẫu nhiên theo seed từ bảng Aurora sáng: primary /
/// secondary / accent là 3 màu khác nhau, đủ sáng trên nền tối.
/// Cùng seed → cùng bộ màu; khác seed → thường ra bộ màu khác.
pub fn random_text_colors(seed: u64) -> RandomTextColors {
    pick_text_colors(seed, &RANDOM_TEXT_COLORS)
}

/// 3 màu chữ ngẫu nhiên theo seed từ bảng tối (nền sáng): 3 màu
/// khác nhau, đều đủ đậm để đọc trên nền pastel/kính mờ sáng.
pub fn random_text_colors_dark(seed: u64) -> RandomTextColors {
    pick_text_colors(seed, &RANDOM_TEXT_COLORS_DARK)
}

/// Chọn 3 màu khác nhau từ 1 bảng màu cho trước theo seed. Bảng ngắn
/// (< 3 màu) thì giữ hành vi cũ: 3 màu đầu, thiếu thì lặp màu đầu.
pub fn random_text_colors_from(palette: &[&str], seed: u64) -> RandomTextColors {
    if palette.len() >= 3 {
        return pick_text_colors(seed, palette);
    }
    let mut picked: Vec<&str> = Vec::new();
    for c in palette {
        if !picked.contains(c) {
            picked.push(c);
        }
        if picked.len() == 3 {
            break;
        }
    }
    while picked.len() < 3 {
        picked.push(palette.first().copied().unwrap_or("#f4f9ff"));
    }
    RandomTextColors {
        primary: Rgba::from_hex(picked[0], 1.0),
        secondary: Rgba::from_hex(picked[1], 1.0),
        accent: Rgba::from_hex(picked[2], 1.0),
    }
}

impl Palette {
    /// Đổi màu chữ chính/phụ/mờ của palette sang 3 màu NGẪU NHIÊN theo
    /// seed (bảng Aurora) và trả bộ màu đó để dùng cho chữ accent.
    /// Khung/nền/viền/accent thương hiệu/màu ngữ nghĩa (xanh lá/đỏ/vàng)
    /// giữ nguyên — chỉ chữ đổi màu.
    pub fn randomize_text(&mut self, seed: u64) -> RandomTextColors {
        let tc = random_text_colors(seed);
        self.ink = tc.primary;
        self.ink2 = tc.secondary;
        self.mute = tc.secondary;
        tc
    }
}

/// Port JS theme.randomTextColor — nay chọn 1 màu trong bảng Aurora
/// theo hash của `seed` (mỗi lần render ra màu khác nhau).
pub fn random_text_color(seed: &str) -> Rgba {
    // FNV-1a 64-bit trên chuỗi seed.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in seed.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let idx = (xorshift_step(h) % RANDOM_TEXT_COLORS.len() as u64) as usize;
    Rgba::from_hex(RANDOM_TEXT_COLORS[idx], 1.0)
}

pub fn new_pixmap(w: u32, h: u32) -> Pixmap {
    Pixmap::new(w, h).expect("pixmap")
}

pub fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut p = Paint::default();
        p.set_color(color.color());
        p.anti_alias = true;
        pm.fill_rect(r, &p, Transform::identity(), None);
    }
}

pub fn round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn fill_round_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
    if let Some(path) = round_rect_path(x, y, w, h, r) {
        let mut p = Paint::default();
        p.set_color(color.color());
        p.anti_alias = true;
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn stroke_round_rect(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Rgba,
    width: f32,
) {
    if let Some(path) = round_rect_path(x, y, w, h, r) {
        let mut p = Paint::default();
        p.set_color(color.color());
        p.anti_alias = true;
        let st = Stroke {
            width,
            ..Default::default()
        };
        pm.stroke_path(&path, &p, &st, Transform::identity(), None);
    }
}

/// Đường tròn (cx, cy, r) bằng 4 cung bezier — tiny-skia không có arc().
pub fn circle_path(cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    arc_path(cx, cy, r, 0.0, std::f32::consts::TAU)
}

/// Cung tròn bằng các đoạn bezier (góc radian, chiều kim đồng hồ như canvas).
/// Dùng cho icon (nửa vòng, 3/4 vòng...) và vòng tròn đầy đủ.
pub fn arc_path(cx: f32, cy: f32, r: f32, start: f32, end: f32) -> Option<tiny_skia::Path> {
    if r <= 0.0 || !end.is_finite() || !start.is_finite() {
        return None;
    }
    let mut sweep = end - start;
    if sweep <= 0.0 {
        sweep += std::f32::consts::TAU;
    }
    if sweep > std::f32::consts::TAU {
        sweep = std::f32::consts::TAU;
    }
    // Chia thành các đoạn <= 90°; kappa = 4/3 * tan(delta/4).
    let segments = (sweep / (std::f32::consts::FRAC_PI_2)).ceil().max(1.0) as usize;
    let delta = sweep / segments as f32;
    let kappa = 4.0 / 3.0 * (delta / 4.0).tan();
    let mut pb = PathBuilder::new();
    let mut angle = start;
    let p0 = (cx + r * angle.cos(), cy + r * angle.sin());
    pb.move_to(p0.0, p0.1);
    for _ in 0..segments {
        let a1 = angle + delta;
        let p1 = (cx + r * a1.cos(), cy + r * a1.sin());
        let c1 = (
            cx + r * angle.cos() - r * kappa * angle.sin(),
            cy + r * angle.sin() + r * kappa * angle.cos(),
        );
        let c2 = (
            cx + r * a1.cos() + r * kappa * a1.sin(),
            cy + r * a1.sin() - r * kappa * a1.cos(),
        );
        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
        angle = a1;
    }
    if sweep >= std::f32::consts::TAU - 0.001 {
        pb.close();
    }
    pb.finish()
}

/// Ellipse bằng 4 cung bezier (kappa chuẩn).
pub fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    let k = 0.552_284_75f32;
    let mut pb = PathBuilder::new();
    pb.move_to(cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ry * k, cx + rx * k, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - rx * k, cy + ry, cx - rx, cy + ry * k, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ry * k, cx - rx * k, cy - ry, cx, cy - ry);
    pb.cubic_to(cx + rx * k, cy - ry, cx + rx, cy - ry * k, cx + rx, cy);
    pb.close();
    pb.finish()
}

pub fn fill_path(pm: &mut Pixmap, path: &tiny_skia::Path, color: Rgba) {
    let mut p = Paint::default();
    p.set_color(color.color());
    p.anti_alias = true;
    pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);
}

pub fn stroke_path(pm: &mut Pixmap, path: &tiny_skia::Path, color: Rgba, width: f32) {
    let mut p = Paint::default();
    p.set_color(color.color());
    p.anti_alias = true;
    let st = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Default::default()
    };
    pm.stroke_path(path, &p, &st, Transform::identity(), None);
}

pub fn linear_gradient_rect(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    stops: &[(f32, Rgba)],
) {
    let sg = match LinearGradient::new(
        Point::from_xy(x0, y0),
        Point::from_xy(x1, y1),
        stops
            .iter()
            .map(|(p, c)| GradientStop::new(*p, c.color()))
            .collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(g) => g,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = sg;
    paint.anti_alias = true;
    if r <= 0.0 {
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    } else if let Some(path) = round_rect_path(x, y, w, h, r) {
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn radial_glow(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Rgba) {
    let sg = match RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        r.max(1.0),
        vec![
            GradientStop::new(0.0, color.color()),
            GradientStop::new(1.0, Rgba(0, 0, 0, 0.0).color()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(g) => g,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = sg;
    paint.anti_alias = true;
    if let Some(rect) = Rect::from_xywh(0.0, 0.0, pm.width() as f32, pm.height() as f32) {
        pm.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

/// Vùng cắt khi blend ảnh: toàn bộ / bo góc / tròn.
#[derive(Clone, Copy)]
pub enum Clip {
    None,
    RoundRect { x: f32, y: f32, w: f32, h: f32, r: f32 },
    Circle { cx: f32, cy: f32, r: f32 },
}

impl Clip {
    fn contains(&self, x: f32, y: f32) -> bool {
        match *self {
            Clip::None => true,
            Clip::Circle { cx, cy, r } => (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r,
            Clip::RoundRect { x: rx, y: ry, w, h, r } => {
                // Tên field (rx/ry) khác tên điểm (x/y): bản cũ bind field
                // thành x/y nên so sánh luôn sai và contains() trả false
                // với mọi pixel — ảnh blend bằng RoundRect (media-card,
                // thumbnail picker) không hiện gì cả.
                if x < rx || x >= rx + w || y < ry || y >= ry + h {
                    return false;
                }
                let rr = r.min(w / 2.0).min(h / 2.0).max(0.0);
                let cx = (x - rx).clamp(rr, w - rr);
                let cy = (y - ry).clamp(rr, h - rr);
                (x - (rx + cx)) * (x - (rx + cx)) + (y - (ry + cy)) * (y - (ry + cy)) <= rr * rr
            }
        }
    }
}

pub fn blend_image(pm: &mut Pixmap, img: &RgbaImage, ox: i32, oy: i32, alpha: f32) {
    blend_image_clipped(pm, img, ox, oy, alpha, Clip::None);
}

/// Blend ảnh RGBA lên pixmap với alpha tổng, có cắt theo Clip.
pub fn blend_image_clipped(
    pm: &mut Pixmap,
    img: &RgbaImage,
    ox: i32,
    oy: i32,
    alpha: f32,
    clip: Clip,
) {
    let (iw, ih) = img.dimensions();
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    if iw == 0 || ih == 0 || pw <= 0 || ph <= 0 || alpha <= 0.0 {
        return;
    }
    let y_start = 0.max(-oy);
    let y_end = (ih as i32).min(ph - oy);
    let x_start = 0.max(-ox);
    let x_end = (iw as i32).min(pw - ox);
    if y_start >= y_end || x_start >= x_end {
        return;
    }
    let raw = img.as_raw();
    let iw_usize = iw as usize;
    let pw_usize = pw as usize;
    let data = pm.pixels_mut();
    let alpha_u32 = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    if alpha_u32 == 0 {
        return;
    }

    if matches!(clip, Clip::None) && alpha_u32 == 255 {
        for y in y_start..y_end {
            let dy = (oy + y) as usize;
            let src_row = (y as usize) * iw_usize;
            let dst_row = dy * pw_usize;
            for x in x_start..x_end {
                let si = (src_row + x as usize) * 4;
                let sa = raw[si + 3] as u32;
                if sa == 0 {
                    continue;
                }
                let di = dst_row + (ox + x) as usize;
                let sr = raw[si];
                let sg = raw[si + 1];
                let sb = raw[si + 2];
                if sa == 255 {
                    // SAFETY: alpha is 255 so r/g/b <= 255 == a.
                    data[di] = PremultipliedColorU8::from_rgba(sr, sg, sb, 255).unwrap_or(data[di]);
                    continue;
                }
                let dst = data[di];
                let inv = 255 - sa;
                let oa = ((sa * 255 + dst.alpha() as u32 * inv + 127) / 255).min(255) as u8;
                let or = (((sr as u32 * sa) + dst.red() as u32 * inv + 127) / 255).min(oa as u32) as u8;
                let og = (((sg as u32 * sa) + dst.green() as u32 * inv + 127) / 255).min(oa as u32) as u8;
                let ob = (((sb as u32 * sa) + dst.blue() as u32 * inv + 127) / 255).min(oa as u32) as u8;
                data[di] = PremultipliedColorU8::from_rgba(or, og, ob, oa).unwrap_or(dst);
            }
        }
        return;
    }

    for y in y_start..y_end {
        let dy = oy + y;
        let src_row = (y as usize) * iw_usize;
        let dst_row = (dy as usize) * pw_usize;
        for x in x_start..x_end {
            let dx = ox + x;
            if !clip.contains(dx as f32 + 0.5, dy as f32 + 0.5) {
                continue;
            }
            let si = (src_row + x as usize) * 4;
            let sa = (raw[si + 3] as u32 * alpha_u32 + 127) / 255;
            if sa == 0 {
                continue;
            }
            let di = dst_row + dx as usize;
            let sr = raw[si];
            let sg = raw[si + 1];
            let sb = raw[si + 2];
            if sa == 255 {
                data[di] = PremultipliedColorU8::from_rgba(sr, sg, sb, 255).unwrap_or(data[di]);
                continue;
            }
            let dst = data[di];
            let inv = 255 - sa;
            let oa = ((sa * 255 + dst.alpha() as u32 * inv + 127) / 255).min(255) as u8;
            let or = (((sr as u32 * sa) + dst.red() as u32 * inv + 127) / 255).min(oa as u32) as u8;
            let og = (((sg as u32 * sa) + dst.green() as u32 * inv + 127) / 255).min(oa as u32) as u8;
            let ob = (((sb as u32 * sa) + dst.blue() as u32 * inv + 127) / 255).min(oa as u32) as u8;
            data[di] = PremultipliedColorU8::from_rgba(or, og, ob, oa).unwrap_or(dst);
        }
    }
}

// ===========================================================================
// Ảnh nền theme — port core/canvas/themeBackgrounds.js
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ThemeBackground {
    pub id: &'static str,
    pub key: &'static str,
    pub name: &'static str,
    pub file: &'static str,
    /// URL CDN tải ảnh khi đĩa chưa có (JS `BACKGROUNDS[].url`).
    pub url: &'static str,
}

/// Tên file lưu lựa chọn trong thư mục theme/ (JS `SELECTION_FILE`).
pub const SELECTION_FILE_NAME: &str = "selection.json";

/// Nguồn ảnh 04–06 (ảnh thật, KHÔNG dùng ảnh AI):
/// - 04: "Colorful aurora borealis", Alan Labisch, Unsplash (CC0) —
///   https://commons.wikimedia.org/wiki/File:Colorful_aurora_borealis_(Unsplash).jpg
/// - 05: Cực quang trên hồ Bear, căn cứ Eielson, Alaska — ảnh Không quân
///   Mỹ, SrA Joshua Strang (Public Domain) —
///   https://commons.wikimedia.org/wiki/File:Aurora_borealis_over_Eielson_Air_Force_Base,_Alaska.jpg
/// - 06: Cực quang phản chiếu trên mặt nước, Aleks Dahlberg, Unsplash (CC0) —
///   https://commons.wikimedia.org/wiki/File:Aleks_Dahlberg_2017_(Unsplash).jpg
/// URL tải là bản thumb 960px của Wikimedia (JPEG, nhỏ hơn nhiều so với
/// giới hạn 8MB của /theme); bản gốc nằm cùng trang file trên.
pub const BACKGROUNDS: &[ThemeBackground] = &[
    ThemeBackground {
        id: "1",
        key: "27",
        name: "Aurora Muse 01",
        file: "hinh-nen-gai-xinh-sexy-27.jpg",
        url: "https://thoitietmiennam.edu.vn/wp-content/uploads/2026/08/hinh-nen-gai-xinh-sexy-27.jpg",
    },
    ThemeBackground {
        id: "2",
        key: "18",
        name: "Aurora Muse 02",
        file: "hinh-nen-gai-xinh-sexy-18.jpg",
        url: "https://thoitietmiennam.edu.vn/wp-content/uploads/2026/08/hinh-nen-gai-xinh-sexy-18.jpg",
    },
    ThemeBackground {
        id: "3",
        key: "16",
        name: "Aurora Muse 03",
        file: "hinh-nen-gai-xinh-sexy-16.jpg",
        url: "https://thoitietmiennam.edu.vn/wp-content/uploads/2026/08/hinh-nen-gai-xinh-sexy-16.jpg",
    },
    ThemeBackground {
        id: "4",
        key: "04",
        name: "Aurora Muse 04",
        file: "aurora-muse-04.jpg",
        url: "https://thumb.wikimedia.org/wikipedia/commons/thumb/b/bf/Colorful_aurora_borealis_%28Unsplash%29.jpg/960px-Colorful_aurora_borealis_%28Unsplash%29.jpg?utm_source=commons.wikimedia.org&utm_campaign=index&utm_content=thumbnail&_=20170901131144",
    },
    ThemeBackground {
        id: "5",
        key: "05",
        name: "Aurora Muse 05",
        file: "aurora-muse-05.jpg",
        url: "https://thumb.wikimedia.org/wikipedia/commons/thumb/d/d3/Aurora_borealis_over_Eielson_Air_Force_Base%2C_Alaska.jpg/960px-Aurora_borealis_over_Eielson_Air_Force_Base%2C_Alaska.jpg?utm_source=commons.wikimedia.org&utm_campaign=index&utm_content=thumbnail&_=20070403104428",
    },
    ThemeBackground {
        id: "6",
        key: "06",
        name: "Aurora Muse 06",
        file: "aurora-muse-06.jpg",
        url: "https://thumb.wikimedia.org/wikipedia/commons/thumb/9/9c/Aleks_Dahlberg_2017_%28Unsplash%29.jpg/960px-Aleks_Dahlberg_2017_%28Unsplash%29.jpg?utm_source=commons.wikimedia.org&utm_campaign=index&utm_content=thumbnail&_=20170824231040",
    },
];

/// Tên file lưu danh sách theme tự thêm trong thư mục theme/ (cạnh
/// `selection.json`). KHÔNG dùng `theme/sources.json` — không có code
/// nào đọc file đó.
pub const CUSTOM_FILE_NAME: &str = "custom.json";

/// 1 nền theme tự thêm lúc chạy — mọi trường owned (đọc từ JSON lúc
/// chạy, không phải hằng compile-time như `ThemeBackground`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeBackgroundOwned {
    pub id: String,
    pub key: String,
    pub name: String,
    pub file: String,
    pub url: String,
}

impl From<&ThemeBackground> for ThemeBackgroundOwned {
    fn from(b: &ThemeBackground) -> Self {
        ThemeBackgroundOwned {
            id: b.id.to_string(),
            key: b.key.to_string(),
            name: b.name.to_string(),
            file: b.file.to_string(),
            url: b.url.to_string(),
        }
    }
}

/// Đọc danh sách theme tự thêm từ `theme/custom.json` — file thiếu/hỏng
/// → rỗng (không crash, chỉ mất theme custom).
pub fn read_custom_backgrounds(dir: &Path) -> Vec<ThemeBackgroundOwned> {
    match fs::read_to_string(dir.join(CUSTOM_FILE_NAME)) {
        Ok(text) => {
            serde_json::from_str::<Vec<ThemeBackgroundOwned>>(&text).unwrap_or_default()
        }
        Err(_) => Vec::new(),
    }
}

/// Ghi danh sách theme tự thêm (atom tmp+rename, như write_selection).
pub fn write_custom_backgrounds(
    dir: &Path,
    list: &[ThemeBackgroundOwned],
) -> Result<(), String> {
    if let Err(e) = fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu theme: {e}"));
    }
    let path = dir.join(CUSTOM_FILE_NAME);
    let tmp_path = dir.join(format!("{CUSTOM_FILE_NAME}.{}.tmp", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        fs::write(
            &tmp_path,
            serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".to_string()),
        )?;
        fs::rename(&tmp_path, &path)?;
        Ok(())
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(format!("Không thể lưu theme: {e}"))
        }
    }
}

/// Toàn bộ thư viện nền: 6 ảnh Aurora tĩnh + theme tự thêm (overlay).
/// Mọi chỗ tra cứu nền phải dùng hàm này thay vì `BACKGROUNDS` trực tiếp
/// (không thì theme mới thêm sẽ không được /theme, gallery, random
/// nhìn thấy). Overlay đọc từ `theme/custom.json` trong `theme_dir()`
/// (cùng thư mục với `selection.json`) mỗi lần gọi — file nhỏ nên
/// không cache (tránh cache cũ sau khi thêm theme mới).
pub fn all_backgrounds() -> Vec<ThemeBackgroundOwned> {
    all_backgrounds_in(&theme_dir())
}

/// Như `all_backgrounds()` nhưng đọc overlay từ thư mục được truyền vào
/// (không dùng `theme_dir()` toàn cục) — để `read_selection(dir)` và
/// `download_background(id, dir)` kiểm tra đúng thư mục của chúng, không
/// bị test khác đổi `THEME_DIR` song song làm sai kết quả.
pub fn all_backgrounds_in(dir: &Path) -> Vec<ThemeBackgroundOwned> {
    let mut out: Vec<ThemeBackgroundOwned> =
        BACKGROUNDS.iter().map(ThemeBackgroundOwned::from).collect();
    out.extend(read_custom_backgrounds(dir));
    out
}

/// Id mới cho theme tự thêm = max id số hiện có + 1 ("4", "5", …).
/// Tính trên thư mục theme được truyền vào (không dùng `theme_dir()`
/// toàn cục — để test cô lập đúng thư mục).
pub fn next_custom_id(dir: &Path) -> String {
    let mut max = BACKGROUNDS
        .iter()
        .filter_map(|b| b.id.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    for b in read_custom_backgrounds(dir) {
        if let Ok(n) = b.id.parse::<u32>() {
            max = max.max(n);
        }
    }
    (max + 1).to_string()
}

/// Chuẩn hóa ảnh thành JPEG nền theme: decode mọi định dạng `image` đọc
/// được (JPEG/PNG/WebP/GIF), downscale cạnh dài về tối đa 1920px, encode
/// lại JPEG q85 — pipeline theme giữ nguyên "chỉ JPEG" nên không cần
/// sửa `load_theme_photo`.
pub fn normalize_theme_image(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|_| "Ảnh không đọc được (cần JPEG, PNG, WebP hoặc GIF).".to_string())?;
    let img = if img.width().max(img.height()) > 1920 {
        img.resize(1920, 1920, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    let mut buf = Vec::new();
    {
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
        enc.encode_image(&rgb)
            .map_err(|e| format!("Không mã hóa được JPEG: {e}"))?;
    }
    Ok(buf)
}

/// Port JS `resolveStoredSelection`: chỉ `mode: "manual"` + id hợp lệ mới
/// khóa ảnh; mọi trường hợp còn lại (kể cả lựa chọn cũ lưu trước khi có
/// trường `mode`) đều về `"random"`. Id hợp lệ = trong `BACKGROUNDS`
/// hoặc trong overlay `custom.json` của chính thư mục `dir` được truyền
/// vào (không dùng `theme_dir()` toàn cục — để test song song không làm
/// sai kết quả khi test khác đổi `THEME_DIR`).
pub fn resolve_stored_selection(value: &serde_json::Value, dir: &Path) -> String {
    let selected = value
        .get("selected")
        .and_then(|x| x.as_str())
        .unwrap_or("random")
        .to_string();
    let mode = value.get("mode").and_then(|x| x.as_str()).unwrap_or("");
    if mode != "manual" {
        return "random".to_string();
    }
    if all_backgrounds_in(dir).iter().any(|b| b.id == selected) {
        selected
    } else {
        "random".to_string()
    }
}

/// Parse nội dung selection.json — file hỏng → `"random"`.
pub fn resolve_selection_text(text: &str, dir: &Path) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) => resolve_stored_selection(&v, dir),
        Err(_) => "random".to_string(),
    }
}

/// Đọc lựa chọn từ `theme/selection.json` trong 1 thư mục cho trước —
/// file thiếu/hỏng → `"random"`.
pub fn read_selection(dir: &Path) -> String {
    match fs::read_to_string(dir.join(SELECTION_FILE_NAME)) {
        Ok(text) => resolve_selection_text(&text, dir),
        Err(_) => "random".to_string(),
    }
}

/// Tìm thư mục `theme/` — biến môi trường `THEME_DIR` trước, rồi đi
/// ngược từ thư mục làm việc và từ thư mục chứa binary (tối đa 8 cấp);
/// không thấy thư mục nào có sẵn thì dùng `<cwd>/theme` (ghi selection
/// sẽ tạo thư mục này).
pub fn theme_dir() -> PathBuf {
    if let Ok(d) = std::env::var("THEME_DIR").or_else(|_| std::env::var("JT_THEME_DIR")) {
        let d = d.trim();
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    let mut first: Option<PathBuf> = None;
    for dir in theme_dir_candidates() {
        if first.is_none() {
            first = Some(dir.clone());
        }
        if dir.is_dir() {
            return dir;
        }
    }
    first.unwrap_or_else(|| PathBuf::from("theme"))
}

/// Ghi `theme/selection.json` atom (file tạm + rename) — port JS
/// `setSelection`: `mode` = `"manual"` khi khóa ảnh, `"random"` khi về
/// ngẫu nhiên; kèm `updatedAt` ISO UTC.
pub fn write_selection(dir: &Path, selected: &str) -> Result<(), String> {
    if let Err(e) = fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu nền theme: {e}"));
    }
    let selection_path = dir.join(SELECTION_FILE_NAME);
    let tmp_path = dir.join(format!("{SELECTION_FILE_NAME}.{}.tmp", std::process::id()));
    let body = serde_json::json!({
        "selected": selected,
        "mode": if selected == "random" { "random" } else { "manual" },
        "updatedAt": iso_now_utc(),
    });
    let write_result = (|| -> std::io::Result<()> {
        fs::write(
            &tmp_path,
            serde_json::to_string_pretty(&body).unwrap_or_else(|_| "{}".to_string()),
        )?;
        fs::rename(&tmp_path, &selection_path)?;
        Ok(())
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(format!("Không thể lưu nền theme: {e}"))
        }
    }
}

/// ISO 8601 UTC từ unix seconds — tính tay, không chrono (civil-from-days
/// của Howard Hinnant).
pub fn iso_from_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000Z")
}

fn iso_now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso_from_unix(secs)
}

fn theme_dir_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("THEME_DIR").or_else(|_| std::env::var("JT_THEME_DIR")) {
        if !d.is_empty() {
            // Override tường minh (test cô lập thư mục theme): chỉ tìm
            // trong đó, không rơi sang theme/ của repo — nếu không ảnh
            // thật trong repo sẽ làm hỏng test "miss" khi thư mục rỗng.
            // Production không đặt biến này nên đường tìm mặc định giữ nguyên.
            out.push(PathBuf::from(d));
            return out;
        }
    }
    let mut push_up = |start: &Path| {
        let mut cur = Some(start);
        for _ in 0..8 {
            match cur {
                Some(p) => {
                    out.push(p.join("theme"));
                    cur = p.parent();
                }
                None => break,
            }
        }
    };
    if let Ok(cwd) = std::env::current_dir() {
        push_up(&cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            push_up(dir);
        }
    }
    out
}

fn find_theme_file(file: &str) -> Option<PathBuf> {
    for dir in theme_dir_candidates() {
        let p = dir.join(file);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Đọc lựa chọn nền từ theme/selection.json — y hệt JS resolveStoredSelection:
/// chỉ mode "manual" + id hợp lệ mới khóa ảnh; còn lại là "random".
pub fn read_theme_selection() -> String {
    for dir in theme_dir_candidates() {
        let p = dir.join(SELECTION_FILE_NAME);
        if let Ok(text) = fs::read_to_string(&p) {
            return resolve_selection_text(&text, &dir);
        }
    }
    "random".to_string()
}

fn photo_cache() -> &'static Mutex<HashMap<String, Option<Arc<RgbaImage>>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<RgbaImage>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Xóa 1 ảnh khỏi cache — gọi sau khi ảnh vừa được tải/lưu thành
/// công lên đĩa (download_background) để lần render sau thấy ảnh mới.
/// Trước đây cache giữ cả `None` vĩnh viễn nên bot đang chạy không bao
/// giờ thấy ảnh mới cho tới khi restart.
pub fn invalidate_theme_photo_cache(id: &str) {
    let Some(bg) = all_backgrounds().into_iter().find(|b| b.id == id) else {
        return;
    };
    if let Ok(mut cache) = photo_cache().lock() {
        cache.remove(bg.file.as_str());
    }
}

/// Tải + giải mã 1 ảnh nền từ đĩa (cache theo id; ảnh hỏng/thiếu → None).
/// Không tải qua mạng ở đây — ảnh do JS prepare() / bot tải sẵn vào theme/.
/// CHỈ cache khi tải được ảnh thật (`Some`): cache `None` sẽ "nhiễm độc"
/// — lần /theme đầu ảnh chưa có thì miss, download xong file đã nằm trên
/// đĩa nhưng mọi render sau vẫn trả None từ cache cho tới khi restart bot.
pub fn load_theme_photo(id: &str) -> Option<Arc<RgbaImage>> {
    let bg = all_backgrounds().into_iter().find(|b| b.id == id)?;
    {
        let cache = photo_cache().lock().ok()?;
        if let Some(hit) = cache.get(bg.file.as_str()) {
            return hit.clone();
        }
    }
    let loaded = find_theme_file(&bg.file)
        .and_then(|p| image::open(&p).ok())
        .map(|img| Arc::new(img.to_rgba8()));
    if let Some(img) = &loaded {
        if let Ok(mut cache) = photo_cache().lock() {
            cache.insert(bg.file.clone(), Some(img.clone()));
        }
    }
    loaded
}

/// Ảnh nền đang active theo lựa chọn hiện tại — y hệt JS prepare():
/// - manual: đúng ảnh đã chọn, thiếu thì fallback gradient (không thay ảnh khác).
/// - random: thử theo thứ tự ngẫu nhiên, lấy ảnh đầu tiên có sẵn trên đĩa.
pub fn active_theme_photo() -> Option<Arc<RgbaImage>> {
    let selected = read_theme_selection();
    if selected != "random" {
        return load_theme_photo(&selected);
    }
    // Xoay ngẫu nhiên theo thời gian (JS random mỗi lần prepare).
    let all = all_backgrounds();
    let start = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as usize)
        .unwrap_or(0)
        % all.len().max(1)) as usize;
    for i in 0..all.len() {
        let bg = &all[(start + i) % all.len()];
        if let Some(img) = load_theme_photo(&bg.id) {
            return Some(img);
        }
    }
    None
}

// ===========================================================================
// Nền Aurora — port JS theme.paintBackground (theme.js)
// ===========================================================================

#[derive(Clone, Copy)]
pub struct BgOptions {
    pub veil_alpha: [f32; 3],
    pub vignette_alpha: f32,
    pub aurora_strength: f32,
}

impl Default for BgOptions {
    fn default() -> Self {
        BgOptions {
            veil_alpha: [0.035, 0.055, 0.075],
            vignette_alpha: 0.08,
            aurora_strength: 0.28,
        }
    }
}

/// Ribbon bezier cũ của nền Aurora — giữ lại cho tham chiếu, không
/// còn gọi trên đường vẽ mới (TEMPLATE §10 cấm).
#[allow(dead_code)]
fn ribbon(pm: &mut Pixmap, w: f32, h: f32, y: f32, bend: f32, color: Rgba, line_width: f32) {
    let shader = match LinearGradient::new(
        Point::from_xy(0.0, y - h * 0.12),
        Point::from_xy(w, y + h * 0.16),
        vec![
            GradientStop::new(0.0, Rgba(0, 0, 0, 0.0).color()),
            GradientStop::new(0.22, color.color()),
            GradientStop::new(0.58, color.color()),
            GradientStop::new(1.0, Rgba(0, 0, 0, 0.0).color()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(s) => s,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = shader;
    paint.anti_alias = true;
    let mut pb = PathBuilder::new();
    pb.move_to(-w * 0.08, y);
    pb.cubic_to(w * 0.24, y - bend, w * 0.58, y + bend, w * 1.08, y - h * 0.08);
    let path = match pb.finish() {
        Some(p) => p,
        None => return,
    };
    let stroke = Stroke {
        width: line_width,
        line_cap: LineCap::Round,
        ..Default::default()
    };
    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// LRU có giới hạn cả số mục lẫn tổng bytes (perf2, phương án C):
/// `HashMap` + `VecDeque` thứ tự dùng (cũ nhất ở đầu). Đầy thì đuổi
/// từng mục cũ nhất, KHÔNG `clear()` toàn bộ như trước (clear toàn bộ
/// làm cache thrash: vừa nạp lại 6 ảnh nền thì lần render sau lại
/// decode lại từ đầu). `get` chạm (touch) mục trúng để nó thành mới
/// nhất; `get` cũng đếm hits/misses để đo hiệu quả cache.
pub(crate) struct LruCache<K, V> {
    map: HashMap<K, (V, usize)>,
    order: VecDeque<K>,
    bytes: usize,
    hits: u64,
    misses: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V> LruCache<K, V> {
    pub(crate) fn new(max_entries: usize, max_bytes: usize) -> Self {
        LruCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            hits: 0,
            misses: 0,
            max_entries,
            max_bytes,
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            self.hits += 1;
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
            self.map.get(key).map(|(v, _)| v)
        } else {
            self.misses += 1;
            None
        }
    }

    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) {
        if let Some((_, old_bytes)) = self.map.remove(&key) {
            self.bytes -= old_bytes;
            if let Some(pos) = self.order.iter().position(|k| *k == key) {
                self.order.remove(pos);
            }
        }
        self.map.insert(key.clone(), (value, bytes));
        self.order.push_back(key);
        self.bytes += bytes;
        while (self.map.len() > self.max_entries || self.bytes > self.max_bytes)
            && self.map.len() > 1
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((_, old_bytes)) = self.map.remove(&oldest) {
                    self.bytes -= old_bytes;
                }
            } else {
                break;
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn hits(&self) -> u64 {
        self.hits
    }

    pub(crate) fn misses(&self) -> u64 {
        self.misses
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

/// Nền card theo TEMPLATE §1 (khung 2 lớp phẳng) — tên cũ giữ nguyên
/// để không đổi call-site.
pub fn paint_aurora_background(pm: &mut Pixmap, w: u32, h: u32) {
    paint_aurora_background_opts(pm, w, h, &BgOptions::default());
}

/// Nền card theo TEMPLATE §1, KHÔNG qua cache base — dùng cho `status` /
/// `stats` / `jobs` (perf2): 3 thẻ này vẽ nền rồi ghi đè nhiều panel, không
/// hưởng lợi từ cache mà còn giữ 1 base ít dùng trong LRU; vẽ trực
/// tiếp (ảnh theme resolve 1 lần).
pub fn paint_aurora_background_nocache(pm: &mut Pixmap, w: u32, h: u32) {
    paint_aurora_background_opts_nocache(pm, w, h, &BgOptions::default());
}

pub fn paint_aurora_background_opts_nocache(
    pm: &mut Pixmap,
    w: u32,
    h: u32,
    opts: &BgOptions,
) {
    let photo = active_theme_photo();
    paint_aurora_background_opts_with_photo(pm, w, h, opts, photo.as_ref());
}

/// Cache ảnh nền theme đã resize theo (ảnh gốc, w, h): mỗi lần render
/// resize lại ảnh full-size về kích thước thẻ (Triangle) tốn CPU.
/// Key bằng địa chỉ Arc của ảnh gốc — `load_theme_photo` đã cache Arc
/// theo file nên cùng 1 file ảnh luôn cùng 1 Arc; ảnh khác (random
/// xoay sang ảnh khác) thì key khác, không sai. Giới hạn 16 entry /
/// 128MB, đuổi LRU từng mục cũ nhất (perf2: trước đây `clear()` toàn
/// bộ khi đầy).
static RESIZED_BG_CACHE: LazyLock<Mutex<LruCache<(usize, u32, u32), Arc<RgbaImage>>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(16, 128 * 1024 * 1024)));

fn resized_theme_bg(img: &Arc<RgbaImage>, dw: u32, dh: u32) -> Arc<RgbaImage> {
    let key = (Arc::as_ptr(img) as usize, dw, dh);
    if let Ok(mut cache) = RESIZED_BG_CACHE.lock() {
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
    }
    let resized = Arc::new(image::imageops::resize(
        &**img,
        dw,
        dh,
        image::imageops::FilterType::Triangle,
    ));
    if let Ok(mut cache) = RESIZED_BG_CACHE.lock() {
        cache.insert(key, resized.clone(), (dw as usize) * (dh as usize) * 4);
    }
    resized
}

#[cfg(test)]
fn resized_bg_cache_len() -> usize {
    RESIZED_BG_CACHE.lock().map(|c| c.len()).unwrap_or(0)
}

/// Cache NỀN CARD ĐÃ VẼ (perf2, phương án C): chỉ cache lớp nền
/// (shell phẳng TEMPLATE §1), KHÔNG cache cả thẻ — đồng hồ sống
/// (`hcm_clock()`), avatar `(mtime, len)` đều vẽ tươi sau khi copy
/// base, nên không bị đóng băng.
///
/// Key = `(w, h, toàn bộ bit BgOptions, địa chỉ Arc ảnh theme đang
/// active — 0 nếu fallback gradient)`. Ảnh xoay ngẫu nhiên thì key
/// đổi theo ảnh → miss và vẽ lại đúng ảnh đó. Cap 16 mục / 64MB,
/// đuổi LRU từng mục cũ nhất.
type BgBaseKey = (u32, u32, [u32; 5], usize);
const BG_BASE_CACHE_MAX_ENTRIES: usize = 16;
const BG_BASE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

static BG_BASE_CACHE: LazyLock<Mutex<LruCache<BgBaseKey, Arc<Pixmap>>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(BG_BASE_CACHE_MAX_ENTRIES, BG_BASE_CACHE_MAX_BYTES)));

/// (hits, misses, số mục) của cache nền đã vẽ — để đo hiệu quả
/// (log `[timing]` / `/jobs` đọc qua đây).
pub fn bg_base_cache_stats() -> (u64, u64, usize) {
    match BG_BASE_CACHE.lock() {
        Ok(c) => (c.hits(), c.misses(), c.len()),
        Err(_) => (0, 0, 0),
    }
}

/// Xóa cache nền đã vẽ (dùng trong test; production không cần gọi —
/// LRU tự đuổi mục cũ).
pub fn bg_base_cache_clear() {
    if let Ok(mut c) = BG_BASE_CACHE.lock() {
        c.clear();
    }
}

/// Vẽ RIÊNG ảnh theme đang active, full-bleed cover-crop, KHÔNG veil/
/// glow / ribbon / sao / khung — để các mẫu menu dùng làm lớp nền đáy
/// rồi phủ overlay riêng của từng mẫu lên trên (kính mờ: theme xuyên
/// qua thẻ). Trả true nếu có ảnh và đã vẽ; false nếu không có ảnh
/// (caller fallback về nền cứng của mẫu đó).
pub fn paint_theme_photo_cover(pm: &mut Pixmap, w: u32, h: u32) -> bool {
    paint_theme_photo_cover_with_photo(pm, w, h, active_theme_photo().as_ref())
}

/// Biến thể `_photo` của `paint_theme_photo_cover`: vẽ bằng đúng ảnh
/// đã resolve sẵn (gọi 1 lần ở `paint_aurora_background_opts`) thay
/// vì resolve lại — ảnh random xoay mỗi lần gọi nên resolve 2 lần
/// có thể ra 2 ảnh khác nhau.
pub fn paint_theme_photo_cover_with_photo(
    pm: &mut Pixmap,
    w: u32,
    h: u32,
    img: Option<&Arc<RgbaImage>>,
) -> bool {
    let Some(img) = img else {
        return false;
    };
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 {
        return false;
    }
    let wf = w as f32;
    let hf = h as f32;
    let scale = (wf / iw as f32).max(hf / ih as f32);
    let dw = (iw as f32 * scale).max(1.0) as u32;
    let dh = (ih as f32 * scale).max(1.0) as u32;
    let resized = resized_theme_bg(&img, dw, dh);
    let ox = ((wf - dw as f32) / 2.0) as i32;
    let oy = ((hf - dh as f32) / 2.0) as i32;
    blend_image(pm, &resized, ox, oy, 1.0);
    true
}

/// Nền card theo TEMPLATE 1 mẫu duy nhất (§1): ảnh theme cover nếu
/// có, không thì phẳng #0a0f1a + khung trong #101c2e inset 16.
/// CÓ cache base (đường mặc định): chỉ dùng đường nhanh khi pixmap
/// còn trống toàn 0 và đúng kích thước — mọi call-site hiện tại đều
/// vẽ lên `new_pixmap` mới nên điều kiện này đúng; nếu pixmap đã có
/// nội dung (blend lên nền cũ) thì vẽ lại trực tiếp, giữ ngữ nghĩa
/// blend cũ. Ảnh theme resolve MỘT lần rồi vẽ bằng đúng ảnh đó
/// (biến thể `_photo`).
pub fn paint_aurora_background_opts(pm: &mut Pixmap, w: u32, h: u32, opts: &BgOptions) {
    let photo = active_theme_photo();
    let key: BgBaseKey = (
        w,
        h,
        [
            opts.veil_alpha[0].to_bits(),
            opts.veil_alpha[1].to_bits(),
            opts.veil_alpha[2].to_bits(),
            opts.vignette_alpha.to_bits(),
            opts.aurora_strength.to_bits(),
        ],
        photo.as_ref().map_or(0, |img| Arc::as_ptr(img) as usize),
    );
    let blank = w > 0
        && h > 0
        && pm.width() == w
        && pm.height() == h
        && pm.data().iter().all(|&b| b == 0);
    if blank {
        let hit = BG_BASE_CACHE
            .lock()
            .ok()
            .and_then(|mut cache| cache.get(&key).cloned());
        if let Some(base) = hit {
            pm.data_mut().copy_from_slice(base.data());
            return;
        }
        // Miss: vẽ nền vào pixmap mới bằng đúng ảnh đã resolve, lưu
        // base rồi copy sang pixmap của caller.
        if let Some(mut base_pm) = Pixmap::new(w, h) {
            paint_aurora_background_opts_with_photo(
                &mut base_pm,
                w,
                h,
                opts,
                photo.as_ref(),
            );
            let base = Arc::new(base_pm);
            if let Ok(mut cache) = BG_BASE_CACHE.lock() {
                cache.insert(key, base.clone(), (w as usize) * (h as usize) * 4);
            }
            pm.data_mut().copy_from_slice(base.data());
            return;
        }
        // Pixmap::new thất bại (w/h = 0): rơi xuống vẽ trực tiếp.
    }
    paint_aurora_background_opts_with_photo(pm, w, h, opts, photo.as_ref());
}

/// Nền card theo TEMPLATE 1 mẫu duy nhất (§1 — khung 2 lớp):
/// ảnh theme cover toàn canvas (KHÔNG veil/glow/ribbon/sao/vignette)
/// nếu có, không thì nền phẳng #0a0f1a; rồi khung trong #101c2e inset
/// 16 (bo 16, hairline trắng 0.08) + khung ngoài hairline inset 5.
/// Tên hàm giữ nguyên (`paint_aurora_background*`) để không đổi
/// signature/call-site: mọi renderer thật đều vẽ trên shell này.
/// `opts` giữ trong signature vì cache key vẫn dùng các bit của nó;
/// nội dung veil/glow/sao cũ không còn vẽ nữa (code vẽ aurora cũ
/// giữ lại ở `paint_fallback_gradient`/`ribbon` phía dưới, không gọi).
pub fn paint_aurora_background_opts_with_photo(
    pm: &mut Pixmap,
    w: u32,
    h: u32,
    opts: &BgOptions,
    photo: Option<&Arc<RgbaImage>>,
) {
    let _ = opts;
    let wf = w as f32;
    let hf = h as f32;
    // Lớp ngoài: ảnh theme cover, không thì phẳng #0a0f1a.
    if !paint_theme_photo_cover_with_photo(pm, w, h, photo) {
        fill_rect(pm, 0.0, 0.0, wf, hf, Rgba::from_hex("#0a0f1a", 1.0));
    }
    // Lớp trong: khung #101c2e inset 16, bo 16, hairline trắng 0.08.
    let hair = Rgba(255, 255, 255, 0.08);
    fill_round_rect(
        pm,
        16.0,
        16.0,
        (wf - 32.0).max(1.0),
        (hf - 32.0).max(1.0),
        16.0,
        Rgba::from_hex("#101c2e", 1.0),
    );
    stroke_round_rect(
        pm,
        16.0,
        16.0,
        (wf - 32.0).max(1.0),
        (hf - 32.0).max(1.0),
        16.0,
        hair,
        1.0,
    );
    // Khung ngoài: hairline inset 5, bo 16.
    stroke_round_rect(
        pm,
        5.0,
        5.0,
        (wf - 10.0).max(1.0),
        (hf - 10.0).max(1.0),
        16.0,
        hair,
        1.0,
    );
}

/// Gradient fallback cũ của nền Aurora — giữ lại cho tham chiếu,
/// không còn gọi trên đường vẽ mới (TEMPLATE §10 cấm gradient nền).
#[allow(dead_code)]
fn paint_fallback_gradient(pm: &mut Pixmap, wf: f32, hf: f32) {
    linear_gradient_rect(
        pm,
        0.0,
        0.0,
        wf,
        hf,
        0.0,
        0.0,
        0.0,
        wf,
        hf,
        &[
            (0.0, Rgba::from_hex("#030914", 1.0)),
            (0.46, Rgba::from_hex("#102b4b", 1.0)),
            (1.0, Rgba::from_hex("#040d1d", 1.0)),
        ],
    );
}

/// Panel nhóm theo TEMPLATE §1/§5: phẳng SURFACE2 #16273f + viền
/// hairline trắng 0.08, KHÔNG gradient, KHÔNG ray sáng. `strip` (nếu
/// có) thành vạch accent phẳng nhỏ trên cùng. Tên hàm + signature
/// giữ nguyên để không đổi call-site.
pub fn panel_aurora(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    strip: Option<Rgba>,
) {
    fill_round_rect(
        pm,
        x,
        y,
        w,
        h,
        r,
        Rgba::from_hex("#16273f", 1.0),
    );
    stroke_round_rect(pm, x, y, w, h, r, Rgba(255, 255, 255, 0.08), s(1.0).max(1.0));
    if let Some(c) = strip {
        fill_round_rect(
            pm,
            x + s(8.0),
            y + s(1.0),
            s(30.0).max((w * 0.2).min(s(100.0))),
            s(2.0),
            s(1.0),
            c.a(0.20),
        );
    }
}

/// Port JS theme.foil: vạch gradient ngang accent → mờ.
pub fn foil(pm: &mut Pixmap, x: f32, y: f32, w: f32, pal: &Palette) {
    let steps = (w as i32).max(24);
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let a = if t < 0.55 {
            1.0 - (t / 0.55) * 0.65
        } else {
            0.35 * (1.0 - (t - 0.55) / 0.45)
        };
        fill_rect(pm, x + w * t, y, (w / steps as f32).ceil() + 1.0, 3.0, pal.accent.a(a.max(0.0)));
    }
}

// ===========================================================================
// Font + text
// ===========================================================================

#[derive(Clone)]
pub struct Fonts {
    pub regular: Font,
    pub bold: Font,
    pub display: Font,
    pub display_bold: Font,
    pub round: Font,
    pub round_bold: Font,
    pub mono: Font,
    pub mono_bold: Font,
}

fn load_font(path: &Path) -> Option<Font> {
    let data = fs::read(path).ok()?;
    Font::from_bytes(data.clone(), FontSettings::default())
        .ok()
        .or_else(|| {
            Font::from_bytes(
                data,
                FontSettings {
                    collection_index: 0,
                    scale: 40.0,
                    load_substitutions: false,
                },
            )
            .ok()
        })
        .or_else(|| {
            let data2 = fs::read(path).ok()?;
            Font::from_bytes(
                data2,
                FontSettings {
                    collection_index: 1,
                    scale: 40.0,
                    load_substitutions: false,
                },
            )
            .ok()
        })
}

fn find_font(cands: &[&str]) -> Option<Font> {
    for c in cands {
        let p = Path::new(c);
        if p.exists() {
            if let Some(f) = load_font(p) {
                return Some(f);
            }
        }
    }
    None
}

/// Font mono nhúng trong binary: JetBrains Mono (OFL 1.1, đủ glyph tiếng
/// Việt). DejaVu Sans Mono trên VM thiếu ~60 glyph hỏi/ngã (Ả Ắ Ấ Ế Ố Ổ
/// Ở Ử Ỷ …) nên text mono tiếng Việt bị rụng chữ (vd "QUẢN" → "QUN").
/// Style "Aurora Flat" (menu_style 7) vẽ label/số/chip bằng mono nên cần
/// font này để chữ Việt đúng trên mọi máy (kể cả máy không có Menlo).
/// Font nhúng base64 trong `crate::mono_fonts` (push-files chỉ nhận file
/// text UTF-8 nên không đẩy được file `.ttf` nhị phân); giấy phép OFL ở
/// `crates/canvas/assets/fonts/OFL.txt`.
fn load_embedded_mono(bold: bool) -> Option<Font> {
    let data = if bold {
        crate::mono_fonts::jetbrains_mono_bold_bytes()
    } else {
        crate::mono_fonts::jetbrains_mono_regular_bytes()
    };
    Font::from_bytes(data, FontSettings::default()).ok()
}

/// Cache font đã parse (OnceLock): font hệ thống không đổi trong vòng
/// đời process — đọc + parse lại 8 font mỗi lần render tốn hàng trăm ms
/// (probe ~5s trên VM throttle, 1.5 CPU chia sẻ). Muốn nhận font mới
/// trên máy thì restart bot. `Font` của fontdue clone rẻ (Arc nội bộ)
/// nên `load()` trả bản clone từ cache.
static FONTS_CACHE: OnceLock<Fonts> = OnceLock::new();

impl Fonts {
    pub fn load() -> Self {
        FONTS_CACHE.get_or_init(Self::load_uncached).clone()
    }

    fn load_uncached() -> Self {
        let regular = find_font(&[
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
        ])
        .expect("no system font");
        let bold = find_font(&[
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "C:\\Windows\\Fonts\\arialbd.ttf",
        ])
        .unwrap_or_else(|| regular.clone());
        let display = find_font(&[
            "/System/Library/Fonts/Supplemental/Georgia.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
            "C:\\Windows\\Fonts\\georgia.ttf",
        ])
        .unwrap_or_else(|| regular.clone());
        let display_bold = find_font(&[
            "/System/Library/Fonts/Supplemental/Georgia Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
            "C:\\Windows\\Fonts\\georgiab.ttf",
        ])
        .unwrap_or_else(|| bold.clone());
        let round = find_font(&[
            "/System/Library/Fonts/Supplemental/Arial Rounded Bold.ttf",
            "/System/Library/Fonts/Avenir.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ])
        .unwrap_or_else(|| regular.clone());
        let round_bold = find_font(&[
            "/System/Library/Fonts/Avenir Next.ttc",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ])
        .unwrap_or_else(|| bold.clone());
        // Mono: ưu tiên JetBrains Mono nhúng sẵn (đủ glyph tiếng Việt),
        // fallback font hệ thống như trước nếu file nhúng lỗi.
        let mono = load_embedded_mono(false)
            .or_else(|| {
                find_font(&[
                    "/System/Library/Fonts/Menlo.ttc",
                    "/System/Library/Fonts/Supplemental/Courier New.ttf",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                ])
            })
            .unwrap_or_else(|| regular.clone());
        let mono_bold = load_embedded_mono(true)
            .or_else(|| {
                find_font(&[
                    "/System/Library/Fonts/Supplemental/Courier New Bold.ttf",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
                    "C:\\Windows\\Fonts\\consolab.ttf",
                ])
            })
            .unwrap_or_else(|| bold.clone());
        Self {
            regular,
            bold,
            display,
            display_bold,
            round,
            round_bold,
            mono,
            mono_bold,
        }
    }

    pub fn pick(&self, family: &str) -> &Font {
        match family {
            "JT-Bold" => &self.bold,
            "JT-Display" => &self.display,
            "JT-Display-Bold" => &self.display_bold,
            "JT-Round" => &self.round,
            "JT-Round-Bold" => &self.round_bold,
            "JT-Mono" => &self.mono,
            "JT-Mono-Bold" => &self.mono_bold,
            _ => &self.regular,
        }
    }
}

/// true khi font có glyph cho ký tự (tránh vẽ ô .notdef cho ký tự lạ).
fn has_glyph(font: &Font, ch: char) -> bool {
    font.lookup_glyph_index(ch) != 0
}

pub fn measure_text(fonts: &Fonts, family: &str, text: &str, size: f32) -> f32 {
    let font = fonts.pick(family);
    let t = sanitize_glyphs(text);
    let mut w = 0.0f32;
    for ch in t.chars() {
        if has_glyph(font, ch) {
            w += font.metrics(ch, size).advance_width;
        }
    }
    w
}

pub fn truncate_text(fonts: &Fonts, family: &str, text: &str, size: f32, max_w: f32) -> String {
    let t = sanitize_glyphs(text);
    if measure_text(fonts, family, &t, size) <= max_w {
        return t;
    }
    let mut s = t;
    while s.chars().count() > 1 {
        s.pop();
        let cand = format!("{}…", s);
        if measure_text(fonts, family, &cand, size) <= max_w {
            return cand;
        }
    }
    "…".into()
}

fn draw_glyph(
    pm: &mut Pixmap,
    bitmap: &[u8],
    gw: i32,
    gh: i32,
    gx: i32,
    gy: i32,
    color: Rgba,
) {
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let data = pm.pixels_mut();
    for row in 0..gh {
        let dy = gy + row;
        if dy < 0 || dy >= ph {
            continue;
        }
        for col in 0..gw {
            let dx = gx + col;
            if dx < 0 || dx >= pw {
                continue;
            }
            let cov = bitmap[(row * gw + col) as usize] as f32 / 255.0;
            if cov <= 0.001 {
                continue;
            }
            let sa = color.3 * cov;
            let idx = (dy as u32 * (pw as u32) + dx as u32) as usize;
            let dst = data[idx];
            let da = dst.alpha() as f32 / 255.0;
            let dr = dst.red() as f32 / 255.0;
            let dg = dst.green() as f32 / 255.0;
            let db = dst.blue() as f32 / 255.0;
            let sr = color.0 as f32 / 255.0;
            let sg = color.1 as f32 / 255.0;
            let sb = color.2 as f32 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            let inv = 1.0 / out_a;
            let or = ((sr * sa + dr * da * (1.0 - sa)) * inv * 255.0) as u8;
            let og = ((sg * sa + dg * da * (1.0 - sa)) * inv * 255.0) as u8;
            let ob = ((sb * sa + db * da * (1.0 - sa)) * inv * 255.0) as u8;
            data[idx] =
                PremultipliedColorU8::from_rgba(or, og, ob, (out_a * 255.0) as u8).unwrap_or(dst);
        }
    }
}

/// Vẽ text 1 dòng, y = baseline (như canvas alphabetic). Ký tự font không có
/// thì bỏ qua (không vẽ ô .notdef).
pub fn draw_text(
    pm: &mut Pixmap,
    fonts: &Fonts,
    family: &str,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
    align: &str,
) {
    draw_text_max(pm, fonts, family, text, x, y, size, color, align, None);
}

static GLYPH_CACHE: LazyLock<
    Mutex<HashMap<(usize, u32, u32), (fontdue::Metrics, Arc<Vec<u8>>)>>,
> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn rasterize_cached(font: &fontdue::Font, ch: char, size: f32) -> (fontdue::Metrics, Arc<Vec<u8>>) {
    let key = (font as *const fontdue::Font as usize, ch as u32, size.to_bits());
    if let Ok(cache) = GLYPH_CACHE.lock() {
        if let Some((m, bmp)) = cache.get(&key) {
            return (*m, bmp.clone());
        }
    }
    let (metrics, bitmap) = font.rasterize(ch, size);
    let bmp = Arc::new(bitmap);
    if let Ok(mut cache) = GLYPH_CACHE.lock() {
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(key, (metrics, bmp.clone()));
    }
    (metrics, bmp)
}

pub fn draw_text_max(
    pm: &mut Pixmap,
    fonts: &Fonts,
    family: &str,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
    align: &str,
    max_w: Option<f32>,
) {
    let font = fonts.pick(family);
    let t = match max_w {
        Some(mw) => truncate_text(fonts, family, text, size, mw),
        None => sanitize_glyphs(text),
    };
    let tw = measure_text(fonts, family, &t, size);
    let mut cx = match align {
        "center" => x - tw / 2.0,
        "right" => x - tw,
        _ => x,
    };
    for ch in t.chars() {
        if !has_glyph(font, ch) {
            continue;
        }
        let (metrics, bitmap) = rasterize_cached(font, ch, size);
        if metrics.width > 0 && metrics.height > 0 {
            let gx = (cx + metrics.xmin as f32).round() as i32;
            let gy = (y - metrics.height as f32 - metrics.ymin as f32).round() as i32;
            draw_glyph(
                pm,
                &bitmap,
                metrics.width as i32,
                metrics.height as i32,
                gx,
                gy,
                color,
            );
        }
        cx += metrics.advance_width;
    }
}

/// Port JS drawMulticolorText (nhánh vừa chữ): thu nhỏ font xuống tối thiểu
/// 9px (design) cho vừa maxWidth; nếu vẫn không vừa thì cắt "…" (JS nén
/// ngang thay vì cắt — ghi rõ là điểm khác, xem báo cáo).
pub fn draw_text_fit(
    pm: &mut Pixmap,
    fonts: &Fonts,
    family: &str,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
    align: &str,
    max_w: f32,
) {
    let mut fitted = size;
    while fitted > 9.0 && measure_text(fonts, family, text, s(fitted)) > max_w {
        fitted -= 1.0;
    }
    draw_text_max(pm, fonts, family, text, x, y, s(fitted), color, align, Some(max_w));
}

/// Vẽ text căn giữa theo chiều dọc (như canvas textBaseline "middle"):
/// baseline = cy + ymin + height/2 của ký tự đầu.
pub fn draw_text_middle(
    pm: &mut Pixmap,
    fonts: &Fonts,
    family: &str,
    text: &str,
    cx: f32,
    cy: f32,
    size: f32,
    color: Rgba,
) {
    let font = fonts.pick(family);
    let t = sanitize_glyphs(text);
    let ch = t.chars().next().unwrap_or(' ');
    let m = font.metrics(ch, size);
    let baseline = cy + m.ymin as f32 + m.height as f32 / 2.0;
    draw_text(pm, fonts, family, &t, cx, baseline, size, color, "center");
}

/// Vẽ text có bóng đổ mờ (xấp xỉ JS shadowBlur/shadowOffsetY — tiny-skia
/// không có shadow blur nên vẽ bản sao tối lệch xuống dưới trước).
pub fn draw_text_shadowed(
    pm: &mut Pixmap,
    fonts: &Fonts,
    family: &str,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
    align: &str,
    max_w: Option<f32>,
) {
    let off = s(0.8);
    if let Some(mw) = max_w {
        draw_text_max(pm, fonts, family, text, x, y + off, size, Rgba(0, 5, 16, 0.78), align, Some(mw));
        draw_text_max(pm, fonts, family, text, x, y, size, color, align, Some(mw));
    } else {
        draw_text(pm, fonts, family, text, x, y + off, size, Rgba(0, 5, 16, 0.78), align);
        draw_text(pm, fonts, family, text, x, y, size, color, align);
    }
}

/// Port JS theme.label: UPPERCASE + hair-space U+200A giữa các grapheme.
pub fn label(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, size: f32, color: Rgba, align: &str) {
    let upper = sanitize_glyphs(text).to_uppercase();
    let spaced: String = upper
        .chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{200a}");
    draw_text(pm, fonts, "JT-Bold", &spaced, x, y, size, color, align);
}

/// Port JS theme.button: nền accent alpha 0x22, viền alpha .6, chữ 13px bold.
pub fn button(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, w: f32, h: f32, txt: &str, color: Rgba) {
    fill_round_rect(pm, x, y, w, h, s(12.0), color.a(0x22 as f32 / 255.0));
    stroke_round_rect(pm, x, y, w, h, s(12.0), color.a(0.6), s(1.3));
    draw_text(pm, fonts, "JT-Bold", txt, x + w / 2.0, y + h / 2.0 + s(4.0), s(13.0), color, "center");
}

/// Port JS theme.wrapText: tách đoạn theo \n, ngắt từ theo khoảng trắng,
/// từ dài quá thì cắt giữa các ký tự (không bỏ ký tự nào).
pub fn wrap_text_lines(fonts: &Fonts, family: &str, size: f32, text: &str, max_w: f32) -> Vec<String> {
    let source = text.to_string();
    if !max_w.is_finite() || max_w <= 0.0 {
        return source.split(|c| c == '\n' || c == '\r').map(|s| s.to_string()).collect();
    }
    let mut output: Vec<String> = Vec::new();
    for paragraph in source.split(|c| c == '\n' || c == '\r') {
        let words: Vec<&str> = paragraph.split_whitespace().collect();
        if words.is_empty() {
            output.push(String::new());
            continue;
        }
        let mut line = String::new();
        for word in words {
            // Cắt từ dài thành nhiều mảnh vừa max_w.
            let mut pieces: Vec<String> = Vec::new();
            if measure_text(fonts, family, word, size) <= max_w {
                pieces.push(word.to_string());
            } else {
                let mut piece = String::new();
                for ch in sanitize_glyphs(word).chars() {
                    let cand = format!("{}{}", piece, ch);
                    if !piece.is_empty() && measure_text(fonts, family, &cand, size) > max_w {
                        pieces.push(std::mem::take(&mut piece));
                    }
                    piece.push(ch);
                }
                if !piece.is_empty() {
                    pieces.push(piece);
                }
            }
            for (pi, piece) in pieces.iter().enumerate() {
                let sep = if pi == 0 && !line.is_empty() { " " } else { "" };
                let cand = format!("{}{}{}", line, sep, piece);
                if !line.is_empty() && measure_text(fonts, family, &cand, size) > max_w {
                    output.push(std::mem::take(&mut line));
                    line = piece.clone();
                } else {
                    line = cand;
                }
            }
        }
        if !line.is_empty() {
            output.push(line);
        }
    }
    output
}

pub fn short_plays(n: i64) -> String {
    let v = n as f64;
    if v >= 1e9 {
        format!("{:.1}B", v / 1e9)
    } else if v >= 1e6 {
        format!("{:.1}M", v / 1e6)
    } else if v >= 1e3 {
        format!("{:.0}K", v / 1e3)
    } else {
        format!("{}", n)
    }
}

pub fn format_duration(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Encode pixmap thành PNG — nén Best ở RELEASE, Fast ở DEBUG (slow3,
/// đảo quyết định cũ một nửa).
/// ĐÃ ĐO 2026-11-28 (ảnh 1280x896 giả lập thẻ, release): Fast
/// 2.741.019B/2.258ms, Best 1.777.757B/36.273ms — Best nhỏ hơn 35%.
/// Quyết định cũ loại Best vì "encode chậm gấp 16 lần" là sai phép tính:
/// +34ms encode không là gì so với upload ~75KB/s — 35% của thẻ 808KB
/// ≈ 283KB ≈ 3.8s upload (log live /stk dis: send-attach 10820ms).
/// Đo lại bằng bench tạm cùng ngày: Best nhỏ hơn rõ rệt (ảnh tổng hợp
/// nén quá tốt nên tỉ lệ 90% đó không đại diện — lấy số 35% đo trước
/// trên thẻ thật làm chuẩn). Dùng `image` PngEncoder Best + filter
/// Adaptive, lossless như cũ (decode lại đúng pixel). Pixmap giữ pixel
/// premultiplied nên phải un-premultiply trước khi encode.
/// Vì sao chỉ Best ở release: Best chậm gấp ~4 lần khi chưa tối ưu
/// (đo control 2026-11-28: render thẻ /ask đơn lẻ 62.7s Best vs 39.7s
/// Fast trong debug — cả hai đều vượt ngưỡng 10s của test khi VM tải
/// nặng, nhưng Best làm tệ thêm 23s). Bot chạy thật dùng release nên
/// hưởng Best; test/dev dùng debug giữ Fast như cũ.
/// Un-premultiply pixel của Pixmap (premultiplied) về RGBA8 thường —
/// dùng chung cho `encode_png`/`encode_png_fast` (xem ghi chú ở đó).
fn unpremultiply_rgba(pm: &Pixmap) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((pm.width() * pm.height() * 4) as usize);
    for px in pm.pixels() {
        let a = px.alpha();
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let f = |v: u8| ((v as u32 * 255 / a as u32).min(255)) as u8;
            rgba.extend_from_slice(&[f(px.red()), f(px.green()), f(px.blue()), a]);
        }
    }
    rgba
}

/// Avatar monogram PNG vuông (nền SURFACE2 đặc + chữ cái đầu màu accent
/// + vòng accent — đúng ngôn ngữ monogram của `draw_profile_avatar`):
/// placeholder CUỐI cho ảnh stk khung của chủ nhân bot khi mọi đường lấy
/// avatar thật đều thất bại (`get_user_info` không trả chính mình,
/// `get_group_info` không có avatar, cache trống). Trả None chỉ khi
/// encode PNG lỗi — caller khi đó mới rơi về thẻ hướng dẫn cố định.
/// `size` kẹp 64..1024 (stk composite tự resize về 512).
pub fn monogram_avatar_png(initial: char, size: u32) -> Option<Vec<u8>> {
    let size = size.clamp(64, 1024);
    let mut pm = new_pixmap(size, size);
    let pal = aurora_palette();
    let cx = size as f32 / 2.0;
    let cy = size as f32 / 2.0;
    let r = size as f32 / 2.0 - 2.0;
    if let Some(path) = circle_path(cx, cy, r) {
        fill_path(&mut pm, &path, Rgba::from_hex("#16273f", 1.0));
    }
    let fonts = Fonts::load();
    let letter: String = initial.to_uppercase().collect();
    draw_text_middle(
        &mut pm,
        &fonts,
        "JT-Display-Bold",
        &letter,
        cx,
        cy,
        size as f32 * 0.45,
        pal.accent,
    );
    if let Some(path) = circle_path(cx, cy, r) {
        stroke_path(&mut pm, &path, pal.accent, (size as f32 * 0.012).max(2.0));
    }
    encode_png(&pm).ok()
}

pub fn encode_png(pm: &Pixmap) -> Result<Vec<u8>, String> {
    if cfg!(debug_assertions) {
        return pm.encode_png().map_err(|e| e.to_string());
    }
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let rgba = unpremultiply_rgba(pm);
    let mut buf = Vec::new();
    let enc = PngEncoder::new_with_quality(&mut buf, CompressionType::Best, FilterType::Adaptive);
    enc.write_image(&rgba, pm.width(), pm.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Encode pixmap thành PNG với nén Fast — byte decode ra Y HỆT Best
/// (cả hai đều lossless), chỉ file lớn hơn. Dùng cho PNG TRUNG GIAN
/// trong các arm dispatch chuyển sang JPEG (`render.rs`: mybank/get-qr/
/// tutien/style-picker khi gọi qua `render_jpeg`): PNG đó chỉ để
/// decode lại rồi encode JPEG nên kích thước trung gian không ảnh
/// hưởng output cuối — đo perf3 2026-11-30 (release, pixmap thật):
/// Fast nhanh hơn Best 10-27x (vd mybank 1080x2160: 144ms vs
/// 3869ms; menu 750x527: 9ms vs 146ms) trong khi JPEG cuối ra
/// byte-identical (đã verify bằng test `perf3_verify_...`, đã xóa
/// sau khi đo). KHÔNG dùng cho PNG gửi thẳng đi (caro/rank/picker
/// đã chuyển sang JPEG; còn lại giữ Best theo slow3 vì upload Zalo
/// ~4.7-13.3ms/KB vẫn đắt hơn encode).
pub fn encode_png_fast(pm: &Pixmap) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let rgba = unpremultiply_rgba(pm);
    let mut buf = Vec::new();
    let enc = PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Adaptive);
    enc.write_image(&rgba, pm.width(), pm.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Encode pixmap thành JPEG (mặc định quality 88): kích thước nhỏ hơn PNG
/// ~10-20 lần (~50-110 KB thay vì ~800 KB-2.7 MB) giúp upload Zalo < 1s.
pub fn encode_jpeg(pm: &Pixmap, quality: u8) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let w = pm.width();
    let h = pm.height();
    let pixels = pm.pixels();
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for p in pixels {
        let a = p.alpha();
        if a == 255 {
            rgb.push(p.red());
            rgb.push(p.green());
            rgb.push(p.blue());
        } else if a == 0 {
            rgb.push(0);
            rgb.push(0);
            rgb.push(0);
        } else {
            let a_u16 = a as u16;
            rgb.push(((p.red() as u16 * 255) / a_u16).min(255) as u8);
            rgb.push(((p.green() as u16 * 255) / a_u16).min(255) as u8);
            rgb.push(((p.blue() as u16 * 255) / a_u16).min(255) as u8);
        }
    }
    let mut buf = Vec::with_capacity(64 * 1024);
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Khóa serialize các test chạm trạng thái theme toàn cục
    /// (`THEME_DIR` env + cache ảnh theme): test trong cùng binary chạy
    /// song song, không khóa thì test này đổi env trong lúc test kia
    /// load ảnh sẽ ra kết quả sai ngẫu nhiên.
    static THEME_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Màu chữ NGẪU NHIÊN theo seed (user 2026-12-05 19:05): 3 màu
    /// khác nhau, đều trong bảng Aurora cho phép; cùng seed → cùng
    /// bộ màu (deterministic), khác seed → bộ màu thay đổi.
    #[test]
    fn random_text_colors_ba_mau_khac_nhau_trong_bang() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let hex = |c: Rgba| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2);
        for s in [0u64, 1, 12345, 999_999] {
            let tc = random_text_colors(s);
            let colors = [hex(tc.primary), hex(tc.secondary), hex(tc.accent)];
            for c in &colors {
                assert!(
                    RANDOM_TEXT_COLORS.contains(&c.as_str()),
                    "màu {c} phải nằm trong bảng Aurora cho phép"
                );
            }
            assert_ne!(colors[0], colors[1], "primary khác secondary (seed {s})");
            assert_ne!(colors[0], colors[2], "primary khác accent (seed {s})");
            assert_ne!(colors[1], colors[2], "secondary khác accent (seed {s})");
            // Cùng seed → cùng bộ màu (deterministic).
            assert_eq!(tc, random_text_colors(s));
        }
        // Khác seed → bộ màu THAY ĐỔI (random thật, không còn cố định):
        // trong 50 seed phải có hơn 1 bộ 3 khác nhau.
        let trios: std::collections::HashSet<(String, String, String)> = (0..50u64)
            .map(|s| {
                let tc = random_text_colors(s);
                (hex(tc.primary), hex(tc.secondary), hex(tc.accent))
            })
            .collect();
        assert!(trios.len() > 1, "50 seed phải ra hơn 1 bộ màu, got {}", trios.len());
    }

    /// Màu chữ TỐI ngẫu nhiên theo seed (nền sáng): 3 màu khác nhau,
    /// đều nằm trong bảng tối cho phép, đủ đậm để đọc trên nền sáng;
    /// cùng seed → cùng bộ màu, khác seed → bộ màu thay đổi.
    #[test]
    fn random_text_colors_dark_ba_mau_khac_nhau_trong_bang() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let hex = |c: Rgba| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2);
        for s in [0u64, 1, 12345, 999_999] {
            let tc = random_text_colors_dark(s);
            let colors = [hex(tc.primary), hex(tc.secondary), hex(tc.accent)];
            for c in &colors {
                assert!(
                    RANDOM_TEXT_COLORS_DARK.contains(&c.as_str()),
                    "màu {c} phải nằm trong bảng tối cho phép"
                );
                // Độ sáng tương đối thấp: đọc được trên nền pastel/kính mờ sáng.
                let (r, g, b) = (
                    u32::from_str_radix(&c[1..3], 16).unwrap(),
                    u32::from_str_radix(&c[3..5], 16).unwrap(),
                    u32::from_str_radix(&c[5..7], 16).unwrap(),
                );
                let lum = (r * 299 + g * 587 + b * 114) / 1000;
                assert!(lum < 128, "màu {c} quá sáng cho nền sáng (lum {lum})");
            }
            assert_ne!(colors[0], colors[1], "primary khác secondary (seed {s})");
            assert_ne!(colors[0], colors[2], "primary khác accent (seed {s})");
            assert_ne!(colors[1], colors[2], "secondary khác accent (seed {s})");
            assert_eq!(tc, random_text_colors_dark(s));
        }
        // Khác seed → bộ màu thay đổi.
        let trios: std::collections::HashSet<(String, String, String)> = (0..50u64)
            .map(|s| {
                let tc = random_text_colors_dark(s);
                (hex(tc.primary), hex(tc.secondary), hex(tc.accent))
            })
            .collect();
        assert!(trios.len() > 1, "50 seed phải ra hơn 1 bộ màu, got {}", trios.len());
    }

    /// randomize_text đổi đúng ink/ink2/mute, giữ nguyên accent thương hiệu
    /// + màu ngữ nghĩa + nền.
    #[test]
    fn randomize_text_chi_doi_mau_chu() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let mut pal = aurora_palette();
        let before = pal.clone();
        let tc = pal.randomize_text(999);
        assert_eq!(pal.ink, tc.primary);
        assert_eq!(pal.ink2, tc.secondary);
        assert_eq!(pal.mute, tc.secondary);
        assert_eq!(pal.accent, before.accent, "accent thương hiệu giữ nguyên");
        assert_eq!(pal.green, before.green, "màu ngữ nghĩa giữ nguyên");
        assert_eq!(pal.red, before.red, "màu ngữ nghĩa giữ nguyên");
        assert_eq!(pal.gold, before.gold, "màu ngữ nghĩa giữ nguyên");
        assert_eq!(pal.bg0, before.bg0, "nền giữ nguyên");
        assert_eq!(pal.bg1, before.bg1, "nền giữ nguyên");
        assert_eq!(pal.bg2, before.bg2, "nền giữ nguyên");
    }

    /// Cache ảnh theme không được "nhiễm độc" bởi lần miss: lần đầu
    /// chưa có file → None, sau khi file xuất hiện (download xong hoặc
    /// git pull 3 JPG) thì load lại phải thấy ảnh mà không cần restart bot.
    #[test]
    fn load_theme_photo_miss_roi_hit_khong_can_restart() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "theme-cache-test-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        let prev = std::env::var("THEME_DIR").or_else(|_| std::env::var("JT_THEME_DIR")).ok();
        std::env::set_var("THEME_DIR", dir.to_str().unwrap());
        // Dọn cache từ test khác (nếu có) để miss đầu là thật.
        invalidate_theme_photo_cache("1");
        assert!(load_theme_photo("1").is_none(), "chưa có file thì miss");
        // File xuất hiện sau (download_background lưu xong / git pull).
        // JPEG không encode được Rgba8 → dùng Rgb8.
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30]));
        img.save(dir.join("hinh-nen-gai-xinh-sexy-27.jpg"))
            .expect("ghi jpg test");
        let hit = load_theme_photo("1");
        assert!(
            hit.is_some(),
            "file đã có thì load lại phải thấy ảnh, không cần restart"
        );
        // invalidate xóa hit đã cache: xóa file rồi invalidate → miss lại.
        let _ = std::fs::remove_file(dir.join("hinh-nen-gai-xinh-sexy-27.jpg"));
        invalidate_theme_photo_cache("1");
        assert!(
            load_theme_photo("1").is_none(),
            "invalidate xong phải miss lại"
        );
        match prev {
            Some(v) => std::env::set_var("THEME_DIR", v),
            None => std::env::remove_var("THEME_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_overlay_round_trip_va_next_id() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "theme-custom-test-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        // Chưa có custom.json → rỗng; id mới bắt đầu từ 7 (sau 6 ảnh gốc).
        assert!(read_custom_backgrounds(&dir).is_empty());
        assert_eq!(next_custom_id(&dir), "7");
        // Ghi 1 entry rồi đọc lại đúng y hệt.
        let entry = ThemeBackgroundOwned {
            id: "7".to_string(),
            key: "7".to_string(),
            name: "Biển đêm".to_string(),
            file: "custom-7.jpg".to_string(),
            url: String::new(),
        };
        write_custom_backgrounds(&dir, &[entry.clone()]).expect("ghi custom.json");
        assert_eq!(read_custom_backgrounds(&dir), vec![entry]);
        assert_eq!(next_custom_id(&dir), "8");
        // File hỏng → rỗng (không crash).
        std::fs::write(dir.join(CUSTOM_FILE_NAME), "{khong-phai-json").unwrap();
        assert!(read_custom_backgrounds(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_theme_image_png_sang_jpeg_va_downscale() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        use image::{GenericImageView, ImageFormat};
        // PNG nhỏ → JPEG q85, giữ nguyên kích thước.
        let small = image::RgbImage::from_pixel(100, 60, image::Rgb([200, 30, 90]));
        let mut png = Vec::new();
        small
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .expect("encode png test");
        let jpeg = normalize_theme_image(&png).expect("chuẩn hóa png nhỏ");
        assert_eq!(&jpeg[0..3], &[0xFF, 0xD8, 0xFF], "đầu ra phải là JPEG");
        let decoded = image::load_from_memory(&jpeg).expect("decode jpeg");
        assert_eq!(decoded.dimensions(), (100, 60));
        // Ảnh dài 3000px → downscale cạnh dài về 1920px, giữ tỉ lệ.
        let wide = image::RgbImage::from_pixel(3000, 100, image::Rgb([10, 200, 40]));
        let mut png2 = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png2), ImageFormat::Png)
            .expect("encode png test");
        let jpeg2 = normalize_theme_image(&png2).expect("chuẩn hóa png dài");
        let decoded2 = image::load_from_memory(&jpeg2).expect("decode jpeg2");
        assert_eq!(decoded2.dimensions(), (1920, 64));
        // Bytes rác → lỗi.
        assert!(normalize_theme_image(b"khong-phai-anh").is_err());
    }

    #[test]
    fn resolve_stored_selection_chap_nhan_id_custom() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "theme-custom-sel-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        let prev = std::env::var("THEME_DIR").ok();
        std::env::set_var("THEME_DIR", dir.to_str().unwrap());
        // Id "7" chưa có trong overlay → về random.
        let v = serde_json::json!({"selected": "7", "mode": "manual"});
        assert_eq!(resolve_stored_selection(&v, &dir), "random");
        // Thêm overlay id "7" → manual "7" được khóa.
        write_custom_backgrounds(
            &dir,
            &[ThemeBackgroundOwned {
                id: "7".to_string(),
                key: "7".to_string(),
                name: "Biển đêm".to_string(),
                file: "custom-7.jpg".to_string(),
                url: String::new(),
            }],
        )
        .expect("ghi custom.json");
        assert_eq!(resolve_stored_selection(&v, &dir), "7");
        match prev {
            Some(v) => std::env::set_var("THEME_DIR", v),
            None => std::env::remove_var("THEME_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_theme_photo_doc_id_custom() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "theme-custom-load-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        let prev = std::env::var("THEME_DIR").ok();
        std::env::set_var("THEME_DIR", dir.to_str().unwrap());
        invalidate_theme_photo_cache("7");
        write_custom_backgrounds(
            &dir,
            &[ThemeBackgroundOwned {
                id: "7".to_string(),
                key: "7".to_string(),
                name: "Biển đêm".to_string(),
                file: "custom-7.jpg".to_string(),
                url: String::new(),
            }],
        )
        .expect("ghi custom.json");
        assert!(load_theme_photo("7").is_none(), "chưa có file thì miss");
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30]));
        img.save(dir.join("custom-7.jpg")).expect("ghi jpg test");
        assert!(
            load_theme_photo("7").is_some(),
            "file custom đã có thì load được như ảnh gốc"
        );
        match prev {
            Some(v) => std::env::set_var("THEME_DIR", v),
            None => std::env::remove_var("THEME_DIR"),
        }
        invalidate_theme_photo_cache("7");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_round_rect_blend_duoc_anh_vao_trong() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        // Hồi quy: bản cũ bind field RoundRect thành x/y (che tên điểm)
        // nên contains() trả false với mọi pixel — blend_image_clipped
        // với RoundRect không vẽ gì cả (media-card / thumbnail picker
        // trống trơn dù có ảnh).
        let mut pm = new_pixmap(40, 40);
        let img = image::RgbaImage::from_pixel(20, 20, image::Rgba([255, 0, 0, 255]));
        blend_image_clipped(
            &mut pm,
            &img,
            10,
            10,
            1.0,
            Clip::RoundRect {
                x: 10.0,
                y: 10.0,
                w: 20.0,
                h: 20.0,
                r: 4.0,
            },
        );
        // Tâm vùng blend phải đỏ (ảnh đã vào); góc ngoài bo tròn phải
        // giữ nguyên (đen, chưa vẽ).
        let center = pm.pixel(20, 20).expect("pixel giữa");
        assert_eq!((center.red(), center.green(), center.blue()), (255, 0, 0));
        let corner = pm.pixel(10, 10).expect("pixel góc");
        assert_eq!((corner.red(), corner.green(), corner.blue()), (0, 0, 0));
        let outside = pm.pixel(0, 0).expect("pixel ngoài");
        assert_eq!((outside.red(), outside.green(), outside.blue()), (0, 0, 0));
    }

    #[test]
    fn resized_theme_bg_cache_tra_lai_cung_arc() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        // Hồi quy tốc độ: resize lại ảnh nền full-size mỗi lần render
        // tốn CPU — cùng ảnh gốc + cùng kích thước phải trả đúng Arc
        // đã cache, kích thước khác thì entry khác.
        let img = Arc::new(image::RgbaImage::from_pixel(
            40,
            30,
            image::Rgba([10, 20, 30, 255]),
        ));
        let a = resized_theme_bg(&img, 20, 15);
        let b = resized_theme_bg(&img, 20, 15);
        assert!(Arc::ptr_eq(&a, &b), "cùng ảnh + cùng size phải hit cache");
        assert_eq!(a.dimensions(), (20, 15));
        let c = resized_theme_bg(&img, 10, 8);
        assert!(!Arc::ptr_eq(&a, &c), "khác size phải là entry khác");
        assert_eq!(c.dimensions(), (10, 8));
    }

    #[test]
    fn fonts_load_2_lan_deu_dung_duoc() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        // Cache OnceLock: load lần 2 không parse lại vẫn ra font dùng
        // được (không panic, có glyph chữ thường).
        let f1 = Fonts::load();
        let f2 = Fonts::load();
        assert_ne!(f1.pick("JT-Bold").lookup_glyph_index('A'), 0);
        assert_ne!(f2.pick("JT-Bold").lookup_glyph_index('A'), 0);
    }

    #[test]
    fn encode_png_lossless_va_nen_best_nho_hon_fast() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        // encode_png là PNG Best (slow3, xem doc trên encode_png): encode
        // ra PNG hợp lệ, decode lại đúng pixel (lossless), và byte phải
        // NHỎ HƠN hoặc bằng `Pixmap::encode_png` Fast gốc (chứng minh nén
        // Best có tác dụng). Không khóa byte bằng Fast nữa.
        let w = 64u32;
        let h = 48u32;
        let mut pm = Pixmap::new(w, h).expect("pixmap 64x48");
        for (i, px) in pm.pixels_mut().iter_mut().enumerate() {
            let x = (i as u32 % w) as u8;
            let y = (i as u32 / w) as u8;
            *px = PremultipliedColorU8::from_rgba(x.wrapping_mul(4), y.wrapping_mul(5), 200, 255)
                .unwrap();
        }
        let out = encode_png(&pm).expect("encode");
        let orig = pm.encode_png().expect("encode goc");
        assert!(
            out.len() <= orig.len(),
            "Best phải nhỏ hơn hoặc bằng Fast: {} <= {}",
            out.len(),
            orig.len()
        );
        use image::GenericImageView;
        let decoded = image::load_from_memory(&out).expect("decode PNG");
        assert_eq!(decoded.dimensions(), (w, h));
        let rgba = decoded.to_rgba8();
        let p00 = rgba.get_pixel(0, 0);
        let orig00 = pm.pixels()[0].demultiply();
        assert_eq!(
            [p00[0], p00[1], p00[2], p00[3]],
            [orig00.red(), orig00.green(), orig00.blue(), orig00.alpha()]
        );
    }

    #[test]
    fn monogram_avatar_png_ra_png_vuong_co_chu() {
        // Placeholder cuối cho stk khung chủ nhân (bare prefix): PNG
        // vuông đúng size yêu cầu, góc trong suốt (đĩa tròn), tâm đĩa
        // là nền #16273f (không phải trong suốt).
        let bytes = monogram_avatar_png('W', 256).expect("monogram");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']), "PNG magic");
        use image::GenericImageView;
        let decoded = image::load_from_memory(&bytes).expect("decode PNG");
        assert_eq!(decoded.dimensions(), (256, 256));
        let rgba = decoded.to_rgba8();
        // Góc ngoài đĩa tròn phải trong suốt.
        assert_eq!(rgba.get_pixel(0, 0)[3], 0, "goc phai trong suot");
        // Tâm đĩa: nền monogram #16273f (22,39,63) — chữ accent có thể
        // đè lên vài pixel tâm nên chỉ kiểm tra alpha đặc.
        assert_eq!(rgba.get_pixel(128, 128)[3], 255, "tam dia phai dac");
        // Size kẹp: yêu cầu 32 → 64 tối thiểu.
        let small = monogram_avatar_png('J', 32).expect("monogram nho");
        let decoded_small = image::load_from_memory(&small).expect("decode");
        assert_eq!(decoded_small.dimensions(), (64, 64));
    }

    #[test]
    fn encode_jpeg_tao_anh_hop_le_va_nho_hon_png() {
        // Ảnh GIỐNG THẺ THẬT: gradient + nhiễu giả-ngẫu nhiên xác định
        // (mô phỏng ảnh nền photo + chữ/UI của thẻ). Gradient mượt thuần
        // (x, y, x^y) KHÔNG đại diện: PNG Best nén gradient mượt xuống
        // 1312B, nhỏ hơn JPEG88 6454B (đo release) nên assert cũ fail ở
        // release dù encode đúng — Best chỉ thua JPEG trên nội dung có
        // texture như thẻ thật (đo 2026-11-28: JPEG nhỏ hơn PNG 10-20x).
        // Nhiễu ±32 đủ phá bộ lọc PNG nhưng vẫn giữ ảnh giống photo.
        // Đo sau sửa (VM, 256x192): release JPEG88 25850B vs PNG Best
        // 112270B (nhỏ hơn 4.3x); debug PNG Fast còn lớn hơn nên càng thắng.
        let w = 256u32;
        let h = 192u32;
        let mut pm = Pixmap::new(w, h).expect("pixmap");
        let mut s: u32 = 0x9E3779B9;
        for (i, px) in pm.pixels_mut().iter_mut().enumerate() {
            let x = (i as u32 % w) as i16;
            let y = (i as u32 / w) as i16;
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = ((s >> 24) as i16 - 128) / 4;
            let c = |v: i16| v.saturating_add(n).clamp(0, 255) as u8;
            *px = PremultipliedColorU8::from_rgba(c(x), c(y), c(x ^ y), 255).unwrap();
        }
        let png = encode_png(&pm).expect("encode_png");
        let jpg = encode_jpeg(&pm, 88).expect("encode_jpeg");
        assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF]), "JPEG magic header");
        assert!(jpg.len() < png.len(), "JPEG ({}) nhỏ hơn PNG ({})", jpg.len(), png.len());
    }

    /// perf2 phương án C — cache nền đã vẽ: lần 1 miss, lần 2 hit,
    /// 2 base cùng key giống pixel nhau; pixmap không trống thì
    /// không chạm cache (vẽ trực tiếp, giữ ngữ nghĩa blend cũ).
    #[test]
    fn bg_base_cache_hit_giong_pixel_va_dem_hits() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "theme-bg-test-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        let prev = std::env::var("THEME_DIR").ok();
        std::env::set_var("THEME_DIR", dir.to_str().unwrap());
        // Thư mục theme trống → không có ảnh → fallback gradient, key ổn định.
        bg_base_cache_clear();
        let (h0, m0, _) = bg_base_cache_stats();
        let (w, h) = (320u32, 200u32);
        let mut pm1 = Pixmap::new(w, h).expect("pixmap");
        paint_aurora_background_opts(&mut pm1, w, h, &BgOptions::default());
        let mut pm2 = Pixmap::new(w, h).expect("pixmap");
        paint_aurora_background_opts(&mut pm2, w, h, &BgOptions::default());
        let (h1, m1, len) = bg_base_cache_stats();
        assert_eq!(m1 - m0, 1, "lần 1 miss đúng 1");
        assert_eq!(h1 - h0, 1, "lần 2 hit đúng 1");
        assert_eq!(len, 1, "chỉ 1 base trong cache");
        assert_eq!(
            pm1.data(),
            pm2.data(),
            "cùng key → base giống pixel nhau"
        );
        // Pixmap không trống: không chạm cache, vẽ trực tiếp.
        let mut pm3 = Pixmap::new(w, h).expect("pixmap");
        pm3.pixels_mut()[0] =
            PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        paint_aurora_background_opts(&mut pm3, w, h, &BgOptions::default());
        let (h2, m2, _) = bg_base_cache_stats();
        assert_eq!((h2, m2), (h1, m1), "pixmap không trống → không chạm cache");
        assert_eq!(
            pm1.data(),
            pm3.data(),
            "vẽ trực tiếp trên pixmap bẩn phải ra cùng nền (lớp nền phủ kín)"
        );
        match prev {
            Some(v) => std::env::set_var("THEME_DIR", v),
            None => std::env::remove_var("THEME_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
        // Đo riêng cost vẽ nền ở khổ /menu thật (750x527): miss (vẽ
        // đủ lớp) so với hit (copy base đã vẽ).
        bg_base_cache_clear();
        let (bw, bh) = (750u32, 527u32);
        let t1 = std::time::Instant::now();
        let mut pm_a = Pixmap::new(bw, bh).expect("pixmap");
        paint_aurora_background_opts(&mut pm_a, bw, bh, &BgOptions::default());
        let d_miss = t1.elapsed();
        let t2 = std::time::Instant::now();
        let mut pm_b = Pixmap::new(bw, bh).expect("pixmap");
        paint_aurora_background_opts(&mut pm_b, bw, bh, &BgOptions::default());
        let d_hit = t2.elapsed();
        eprintln!("[perf2-test] bg 750x527 miss {d_miss:?} hit {d_hit:?}");
        assert_eq!(pm_a.data(), pm_b.data());
    }

    /// perf2 — cache ảnh nền đã resize: nạp 20 kích thước khác nhau
    /// thì entries ≤ 16 (LRU đuổi mục cũ, không clear toàn bộ).
    #[test]
    fn resized_bg_cache_lru_gioi_han_16() {
        let _theme_guard = THEME_TEST_LOCK.lock().unwrap();
        let img = Arc::new(image::RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([10, 20, 30, 255]),
        ));
        for i in 0..20u32 {
            let _ = resized_theme_bg(&img, 100 + i, 100);
        }
        assert!(
            resized_bg_cache_len() <= 16,
            "resized cache phải ≤ 16 mục, thực tế {}",
            resized_bg_cache_len()
        );
    }
}
