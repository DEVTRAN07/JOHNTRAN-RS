//! Tu Tiên — "Phi Thăng Tiên Giới" (lệnh /tt).
//!
//! Module render card game Tu Tiên, vẽ bằng renderer Canvas THẬT của bot
//! (crate `canvas`: theme.rs Aurora + tiny-skia), KHÔNG dùng ảnh AI.
//! Mọi thẻ dùng banner game làm dải nền đầu thẻ; chữ trong card màu
//! NGẪU NHIÊN mỗi lần render theo quy tắc bot (`Palette::randomize_text`,
//! bảng `RANDOM_TEXT_COLORS` — khung/nền/viền/accent thương hiệu giữ nguyên).
//!
//! Banner: ảnh gốc `image-2a668b7a.png` vẫn in chìm tên cũ "TIÊN GIỚI
//! PHONG THẦN" trên tấm biển ở đầu ảnh + pill "1.0.2 · CHÍ TÂM" ở đáy.
//! Module xử lý cả hai trước khi vẽ:
//!   - cắt bỏ 120px đáy ảnh (mất pill version) lúc nạp banner;
//!   - phủ tấm biển cũ bằng plaque tối + vẽ đè tên mới "PHI THĂNG TIÊN GIỚI"
//!     bằng renderer (không để tên cũ lọt vào mẫu).
//! Chữ thư pháp vàng "Phàm Nhân Tu Tiên" ở giữa banner là artwork gốc của
//! ảnh (không phải tên game) nên giữ lại làm họa tiết nền.
//!
//! Banner nhúng base64 trong `tutien_assets.rs` (JPEG q85 từ ảnh gốc,
//! như /mybank); `banner_image()` dùng bytes nhúng khi không có
//! `set_banner_path`/`set_banner_bytes` (2 hàm sau chỉ còn phục vụ test).
//! Caption kèm thẻ (tag + JOHNTRAN) KHÔNG nằm trong ảnh — xem `CAPTIONS`
//! ở cuối file / báo cáo mẫu.
//!
//! Dữ liệu: mỗi hàm render nhận struct dữ liệu thật của game; hàm `sample()`
//! của từng struct trả dữ liệu GIẢ hợp lý để render mẫu trình user chốt.

use crate::theme::*;
use image::RgbaImage;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use tiny_skia::{PathBuilder, Pixmap};

pub const TT_W: u32 = 750;
const MARGIN: f32 = 30.0;
const CW: f32 = 690.0; // content width = 750 - 2*30
const BAND_H: f32 = 300.0; // chiều cao dải banner đầu thẻ

// ---------------------------------------------------------------------------
// Banner
// ---------------------------------------------------------------------------

static BANNER_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static BANNER_BYTES: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static BANNER_IMG: OnceLock<Option<Arc<RgbaImage>>> = OnceLock::new();

/// Đường dẫn file banner PNG (dùng lúc design / test mẫu).
pub fn set_banner_path(p: impl Into<PathBuf>) {
    if let Ok(mut g) = BANNER_PATH.lock() {
        *g = Some(p.into());
    }
}

/// Bytes banner PNG (đường nhúng base64 khi tích hợp vào bot, như /mybank).
pub fn set_banner_bytes(b: Vec<u8>) {
    if let Ok(mut g) = BANNER_BYTES.lock() {
        *g = Some(b);
    }
}

/// Banner đã xử lý: cắt bỏ đáy ảnh (pill "1.0.2 · CHÍ TÂM"), cache 1 lần.
fn banner_image() -> Option<Arc<RgbaImage>> {
    BANNER_IMG
        .get_or_init(|| {
            let bytes: Vec<u8> = {
                if let Ok(g) = BANNER_BYTES.lock() {
                    if let Some(b) = g.as_ref() {
                        b.clone()
                    } else {
                        drop(g);
                        // Đường chạy thật của bot: banner nhúng base64
                        // trong crate (`tutien_assets.rs`).
                        if let Some(b) = crate::tutien_assets::banner_jpeg_bytes() {
                            b
                        } else {
                            let p = BANNER_PATH.lock().ok()?.clone()?;
                            std::fs::read(p).ok()?
                        }
                    }
                } else {
                    return None;
                }
            };
            let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
            let (w, h) = img.dimensions();
            // Cắt 120/640 đáy (theo tỉ lệ ảnh gốc) để bỏ pill version.
            let cut = (h as f32 * 120.0 / 640.0) as u32;
            let keep_h = h.saturating_sub(cut).max(1);
            let cropped = image::imageops::crop_imm(&img, 0, 0, w, keep_h).to_image();
            Some(Arc::new(cropped))
        })
        .clone()
}

/// Vẽ dải banner đầu thẻ (cover-crop 750x300) + phủ biển tên cũ + vẽ tên mới.
fn draw_banner_band(pm: &mut Pixmap, ctx: &Ctx) {
    let w = TT_W as f32;
    if let Some(img) = banner_image() {
        let (iw, ih) = img.dimensions();
        let scale = (w / iw as f32).max(BAND_H / ih as f32);
        let dw = (iw as f32 * scale).round().max(1.0) as u32;
        let dh = (ih as f32 * scale).round().max(1.0) as u32;
        let resized = image::imageops::resize(&*img, dw, dh, image::imageops::FilterType::Triangle);
        let ox = ((w - dw as f32) / 2.0) as i32;
        let oy = ((BAND_H - dh as f32) / 2.0) as i32;
        blend_image(pm, &resized, ox, oy, 1.0);
        // Tấm biển tên cũ trong ảnh gốc: x 400..950, y 95..150 (ảnh 1280x640).
        // Sau cover-scale: nhân với (dw/1280, dh/520-crop) rồi cộng offset.
        let sx = dw as f32 / 1280.0;
        let sy = dh as f32 / 520.0;
        let px = 400.0 * sx + ox as f32 - 8.0;
        let py = 95.0 * sy + oy as f32 - 6.0;
        let pw = 550.0 * sx + 16.0;
        let ph = 55.0 * sy + 12.0;
        fill_round_rect(
            pm,
            px,
            py,
            pw,
            ph,
            10.0,
            Rgba::from_hex("#0a1a30", 0.94),
        );
        stroke_round_rect(
            pm,
            px,
            py,
            pw,
            ph,
            10.0,
            Rgba::from_hex("#f3c46b", 0.9),
            1.5,
        );
        draw_text(
            pm,
            &ctx.fonts,
            "JT-Bold",
            "PHI THĂNG TIÊN GIỚI",
            px + pw / 2.0,
            py + ph - 10.0,
            21.0,
            ctx.tc.accent,
            "center",
        );
    } else {
        // Không có banner: dải gradient Aurora + tên game vẽ bằng renderer.
        linear_gradient_rect(
            pm,
            0.0,
            0.0,
            w,
            BAND_H,
            0.0,
            0.0,
            0.0,
            0.0,
            BAND_H,
            &[
                (0.0, Rgba::from_hex("#102b4b", 1.0)),
                (1.0, Rgba::from_hex("#030914", 1.0)),
            ],
        );
        draw_text(
            pm,
            &ctx.fonts,
            "JT-Bold",
            "PHI THĂNG TIÊN GIỚI",
            w / 2.0,
            170.0,
            40.0,
            ctx.tc.accent,
            "center",
        );
    }
    // Viền vàng mỏng dưới dải banner. Gốc có thêm gradient fade 46px ở
    // đáy dải cho chữ dễ đọc — Flat bỏ hẳn (không có chữ nào đè lên vùng
    // đó), chỉ giữ vạch vàng 2px.
    if !ctx.flat {
        linear_gradient_rect(
            pm,
            0.0,
            BAND_H - 46.0,
            w,
            46.0,
            0.0,
            0.0,
            BAND_H - 46.0,
            0.0,
            BAND_H,
            &[
                (0.0, Rgba::from_hex("#030914", 0.0)),
                (1.0, Rgba::from_hex("#030914", 0.85)),
            ],
        );
    }
    fill_rect(pm, 0.0, BAND_H - 2.0, w, 2.0, Rgba::from_hex("#f3c46b", 0.85));
}

// ---------------------------------------------------------------------------
// Khung vẽ chung
// ---------------------------------------------------------------------------

/// Context 1 lần render: font + palette đã random màu chữ.
pub struct Ctx {
    pub fonts: Fonts,
    pub pal: Palette,
    pub tc: RandomTextColors,
    /// true = style "Aurora Flat": nền/panel phẳng, màu chữ cố định
    /// theo vai trò, label/số mono (JetBrains Mono nhúng sẵn).
    pub flat: bool,
}

impl Ctx {
    pub fn new() -> Self {
        Self::new_flat(false)
    }

    /// `flat = true`: màu chữ CỐ ĐỊNH theo vai trò — KHÔNG gọi
    /// `randomize_text` (render 2 lần giống hệt nhau). `flat = false`
    /// là Aurora cũ, giữ nguyên hành vi random.
    pub fn new_flat(flat: bool) -> Self {
        let fonts = Fonts::load();
        let mut pal = aurora_palette();
        if flat {
            pal.ink2 = Rgba::from_hex(crate::menu_style::FLAT_INK2, 1.0);
            pal.mute = Rgba::from_hex(crate::menu_style::FLAT_MUTE, 1.0);
            let tc = RandomTextColors {
                primary: pal.ink,
                secondary: pal.ink2,
                accent: Rgba::from_hex(crate::menu_style::FLAT_ACCENT, 1.0),
            };
            Ctx { fonts, pal, tc, flat }
        } else {
            let tc = pal.randomize_text(render_seed());
            Ctx { fonts, pal, tc, flat }
        }
    }
}

fn txt(pm: &mut Pixmap, ctx: &Ctx, text: &str, x: f32, y: f32, size: f32, bold: bool, color: Rgba) {
    draw_text(
        pm,
        &ctx.fonts,
        if bold { "JT-Bold" } else { "JT" },
        text,
        x,
        y,
        size,
        color,
        "left",
    );
}

fn txt_c(pm: &mut Pixmap, ctx: &Ctx, text: &str, cx: f32, y: f32, size: f32, bold: bool, color: Rgba) {
    draw_text(
        pm,
        &ctx.fonts,
        if bold { "JT-Bold" } else { "JT" },
        text,
        cx,
        y,
        size,
        color,
        "center",
    );
}

fn txt_r(pm: &mut Pixmap, ctx: &Ctx, text: &str, rx: f32, y: f32, size: f32, bold: bool, color: Rgba) {
    draw_text(
        pm,
        &ctx.fonts,
        if bold { "JT-Bold" } else { "JT" },
        text,
        rx,
        y,
        size,
        color,
        "right",
    );
}

/// Text mono (JetBrains Mono nhúng sẵn) — nhịp 2 font của Aurora Flat.
fn txt_mono(pm: &mut Pixmap, ctx: &Ctx, text: &str, x: f32, y: f32, size: f32, bold: bool, color: Rgba) {
    draw_text(
        pm,
        &ctx.fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        color,
        "left",
    );
}

fn txt_r_mono(pm: &mut Pixmap, ctx: &Ctx, text: &str, rx: f32, y: f32, size: f32, bold: bool, color: Rgba) {
    draw_text(
        pm,
        &ctx.fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        rx,
        y,
        size,
        color,
        "right",
    );
}

/// Chip label mono đậm, chữ cách nhau bằng hair-space như `theme::label`.
fn label_mono(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, size: f32, color: Rgba, align: &str) {
    let upper = sanitize_glyphs(text).to_uppercase();
    let spaced: String = upper
        .chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{200a}");
    draw_text(pm, fonts, "JT-Mono-Bold", &spaced, x, y, size, color, align);
}

fn title_shadow(pm: &mut Pixmap, ctx: &Ctx, text: &str, x: f32, y: f32, size: f32, color: Rgba) {
    draw_text_shadowed(pm, &ctx.fonts, "JT-Bold", text, x, y, size, color, "left", None);
}

/// Khung thẻ: nền Aurora + banner + chip + tiêu đề + gạch vàng. Trả y bắt đầu nội dung.
fn base(h: u32, chip: &str, title: &str, subtitle: &str) -> (Pixmap, Ctx, f32) {
    let ctx = Ctx::new();
    let mut pm = new_pixmap(TT_W, h);
    paint_aurora_background(&mut pm, TT_W, h);
    draw_banner_band(&mut pm, &ctx);
    label(
        &mut pm,
        &ctx.fonts,
        chip,
        MARGIN,
        338.0,
        10.0,
        ctx.tc.accent,
        "left",
    );
    title_shadow(&mut pm, &ctx, title, MARGIN, 380.0, 33.0, ctx.pal.ink);
    txt(
        &mut pm,
        &ctx,
        subtitle,
        MARGIN,
        408.0,
        14.0,
        false,
        ctx.pal.ink2,
    );
    fill_rect(
        &mut pm,
        MARGIN,
        424.0,
        120.0,
        3.0,
        Rgba::from_hex("#f3c46b", 0.9),
    );
    (pm, ctx, 448.0)
}

/// Như `base` nhưng style "Aurora Flat": nền phẳng #0a0f1a (không
/// paint_aurora_background), chip mono, tiêu đề không bóng đổ. Banner
/// art thật + vạch vàng giữ nguyên (xem DESIGN.md vòng nâng cấp).
fn base_flat(h: u32, chip: &str, title: &str, subtitle: &str) -> (Pixmap, Ctx, f32) {
    let ctx = Ctx::new_flat(true);
    let mut pm = new_pixmap(TT_W, h);
    fill_rect(
        &mut pm,
        0.0,
        0.0,
        TT_W as f32,
        h as f32,
        Rgba::from_hex(crate::menu_style::FLAT_BG, 1.0),
    );
    draw_banner_band(&mut pm, &ctx);
    label_mono(
        &mut pm,
        &ctx.fonts,
        chip,
        MARGIN,
        338.0,
        10.0,
        ctx.tc.accent,
        "left",
    );
    txt(&mut pm, &ctx, title, MARGIN, 380.0, 33.0, true, ctx.pal.ink);
    txt(
        &mut pm,
        &ctx,
        subtitle,
        MARGIN,
        408.0,
        14.0,
        false,
        ctx.pal.ink2,
    );
    fill_rect(
        &mut pm,
        MARGIN,
        424.0,
        120.0,
        3.0,
        Rgba::from_hex("#f3c46b", 0.9),
    );
    (pm, ctx, 448.0)
}

fn footer(pm: &mut Pixmap, ctx: &Ctx, h: u32, text: &str) {
    let y = h as f32 - 30.0;
    if ctx.flat {
        txt_mono(pm, ctx, text, MARGIN, y, 12.0, false, ctx.pal.mute);
        txt_r_mono(pm, ctx, "JOHNTRAN-RS", TT_W as f32 - MARGIN, y, 12.0, true, ctx.tc.accent);
    } else {
        txt(pm, ctx, text, MARGIN, y, 12.0, false, ctx.pal.mute);
        txt_r(pm, ctx, "JOHNTRAN-RS", TT_W as f32 - MARGIN, y, 12.0, true, ctx.tc.accent);
    }
}

fn panel(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    panel_aurora(pm, x, y, w, h, 14.0, None);
}

/// Panel theo ctx: Flat → phẳng #101c2e + hairline trắng 0.08 (thay
/// panel_aurora gradient + ray); Aurora → panel_aurora như cũ.
fn panel2(pm: &mut Pixmap, ctx: &Ctx, x: f32, y: f32, w: f32, h: f32) {
    if ctx.flat {
        fill_round_rect(
            pm,
            x,
            y,
            w,
            h,
            14.0,
            Rgba::from_hex(crate::menu_style::FLAT_SURFACE, 1.0),
        );
        stroke_round_rect(pm, x, y, w, h, 14.0, crate::menu_style::flat_hairline(), 1.0);
    } else {
        panel(pm, x, y, w, h);
    }
}

fn section_title(pm: &mut Pixmap, ctx: &Ctx, x: f32, y: f32, title: &str) {
    if ctx.flat {
        txt_mono(pm, ctx, title, x, y, 13.0, true, ctx.tc.accent);
    } else {
        txt(pm, ctx, title, x, y, 13.0, true, ctx.tc.accent);
    }
    fill_rect(pm, x, y + 8.0, 46.0, 2.0, Rgba::from_hex("#62dcff", 0.7));
}

/// Thanh tiến độ bo tròn.
fn bar(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, frac: f32, fill: Rgba) {
    fill_round_rect(pm, x, y, w, h, h / 2.0, Rgba(255, 255, 255, 0.10));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let fw = (w * f).max(h);
        fill_round_rect(pm, x, y, fw, h, h / 2.0, fill);
    }
}

/// 1 hàng "nhãn .... giá trị" trong panel, giá trị căn phải tại `right`.
fn kv(pm: &mut Pixmap, ctx: &Ctx, x: f32, right: f32, y: f32, k: &str, v: &str) {
    if ctx.flat {
        // Flat: label mono 13 mờ UPPERCASE, giá trị mono đậm 15.
        txt_mono(pm, ctx, &k.to_uppercase(), x, y, 13.0, false, ctx.pal.mute);
        txt_r_mono(pm, ctx, v, right, y, 15.0, true, ctx.pal.ink);
    } else {
        txt(pm, ctx, k, x, y, 15.0, false, ctx.pal.ink2);
        txt_r(pm, ctx, v, right, y, 15.0, true, ctx.pal.ink);
    }
}

fn hline(pm: &mut Pixmap, x1: f32, x2: f32, y: f32) {
    if let Some(p) = {
        let mut pb = PathBuilder::new();
        pb.move_to(x1, y);
        pb.line_to(x2, y);
        pb.finish()
    } {
        stroke_path(pm, &p, Rgba(255, 255, 255, 0.08), 1.0);
    }
}

fn circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Rgba) {
    if let Some(p) = circle_path(cx, cy, r) {
        fill_path(pm, &p, color);
    }
}

fn ring(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Rgba, width: f32) {
    if let Some(p) = circle_path(cx, cy, r) {
        stroke_path(pm, &p, color, width);
    }
}

fn fmt_vi(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

fn png(pm: &Pixmap) -> Result<Vec<u8>, String> {
    // perf3 2026-11-30: dùng Fast thay vì Best — mọi thẻ /tt sản xuất
    // đều đi qua `render_jpeg` (qua `render_spec_to_temp`), PNG này chỉ
    // để decode lại rồi encode JPEG nên lossless Fast decode ra Y HỆT
    // Best, JPEG cuối byte-identical, mà encode nhanh hơn 10-27x
    // (menu Tu Tiên 750x1180: Best 1627ms vs Fast 74ms). Đường PNG
    // thẳng (canvas-render/bridge legacy) cũng hưởng lợi: tổng
    // encode+upload vẫn thắng Best ở cả 2 mức upload đã đo (4.7 và
    // 13.3ms/KB) vì Best encode quá chậm trên thẻ lớn này.
    encode_png_fast(pm)
}

// ---------------------------------------------------------------------------
// Dữ liệu mẫu
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Player {
    pub name: String,
    pub realm: String,
    pub realm_tier: u32,
    pub exp: u64,
    pub exp_max: u64,
    pub linh_can: String,
    pub dao_hieu: String,
    pub linh_thach: u64,
    pub luc_chien: u64,
    pub vip: u32,
    /// GĐ4: vũ khí đang mặc / tông môn / đạo lữ (hiện ở panel cuối hồ sơ).
    pub weapon: String,
    pub sect: String,
    pub partner: String,
}

impl Player {
    pub fn sample() -> Self {
        Player {
            name: "Wuang".to_string(),
            realm: "Luyện Khí".to_string(),
            realm_tier: 7,
            exp: 1820,
            exp_max: 2600,
            linh_can: "Hỏa Linh Căn".to_string(),
            dao_hieu: "Thanh Vân Đạo Nhân".to_string(),
            linh_thach: 12_500,
            luc_chien: 8_640,
            vip: 3,
            weapon: "Kiếm Sắt".to_string(),
            sect: "Thanh Vân Tông".to_string(),
            partner: "Tiểu Bạch".to_string(),
        }
    }
    pub fn sample2() -> Self {
        Player {
            name: "Tiểu Bạch".to_string(),
            realm: "Trúc Cơ".to_string(),
            realm_tier: 2,
            exp: 940,
            exp_max: 4100,
            linh_can: "Thủy Linh Căn".to_string(),
            dao_hieu: "Băng Tâm Tiên Tử".to_string(),
            linh_thach: 48_200,
            luc_chien: 12_300,
            vip: 5,
            weapon: "Chưa mặc vũ khí".to_string(),
            sect: "Chưa vào tông".to_string(),
            partner: "Chưa có đạo lữ".to_string(),
        }
    }
}

#[derive(Clone)]
pub struct RankEntry {
    pub rank: u32,
    pub name: String,
    pub value: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum BxhKind {
    LucChien,
    LinhThach,
    Vip,
}

impl BxhKind {
    pub fn label(&self) -> &'static str {
        match self {
            BxhKind::LucChien => "LỰC CHIẾN",
            BxhKind::LinhThach => "LINH THẠCH",
            BxhKind::Vip => "VIP",
        }
    }
    pub fn file_suffix(&self) -> &'static str {
        match self {
            BxhKind::LucChien => "lc",
            BxhKind::LinhThach => "lt",
            BxhKind::Vip => "vip",
        }
    }
}

#[derive(Clone)]
pub struct Item {
    pub name: String,
    pub qty: u32,
    pub tag: String,
    pub rarity: String,
}

#[derive(Clone)]
pub struct ShopItem {
    pub name: String,
    pub price: u64,
    pub desc: String,
    pub tag: String,
}

// ---------------------------------------------------------------------------
// (a) Menu chính
// ---------------------------------------------------------------------------

pub struct MenuStatus {
    pub game_on: bool,
    pub boss_auto: bool,
    pub daichien_auto: bool,
    pub players: u32,
}

impl MenuStatus {
    pub fn sample() -> Self {
        MenuStatus {
            game_on: true,
            boss_auto: true,
            daichien_auto: false,
            players: 128,
        }
    }
}

fn toggle_chip(pm: &mut Pixmap, ctx: &Ctx, x: f32, y: f32, on: bool) {
    let (bg, label) = if on {
        (ctx.pal.green, "BẬT")
    } else {
        (ctx.pal.red, "TẮT")
    };
    fill_round_rect(pm, x, y, 64.0, 26.0, 13.0, bg.a(0.22));
    stroke_round_rect(pm, x, y, 64.0, 26.0, 13.0, bg, 1.2);
    txt_c(pm, ctx, label, x + 32.0, y + 18.0, 12.0, true, bg);
}

pub fn render_menu(st: &MenuStatus) -> Result<Vec<u8>, String> {
    let h = 1180u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · /tt", "BÍ TỊCH TU TIÊN", "Phi Thăng Tiên Giới — tu luyện, vượt ải, tranh bá tông môn");
    // Trạng thái game
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "TRẠNG THÁI");
    let rows = [
        ("Game Tu Tiên", st.game_on),
        ("Boss tự động", st.boss_auto),
        ("Đại chiến 20h Chủ Nhật", st.daichien_auto),
    ];
    let mut ry = y + 52.0;
    for (i, (label, on)) in rows.iter().enumerate() {
        txt(&mut pm, &ctx, label, MARGIN + 18.0, ry, 15.0, false, ctx.pal.ink);
        toggle_chip(&mut pm, &ctx, MARGIN + CW - 82.0, ry - 18.0, *on);
        if i < rows.len() - 1 {
            hline(&mut pm, MARGIN + 18.0, MARGIN + CW - 18.0, ry + 12.0);
        }
        ry += 34.0;
    }
    txt_r(
        &mut pm,
        &ctx,
        &format!("{} đạo hữu đang tu luyện", st.players),
        MARGIN + CW - 18.0,
        y + 26.0,
        12.0,
        false,
        ctx.pal.mute,
    );
    y += 138.0;
    // Nhóm lệnh — 2 cột x 4 hàng
    let groups: [(&str, &str); 8] = [
        ("HỒ SƠ", "/tt hoso · linhcan · daohieu · diemdanh"),
        ("TU LUYỆN", "/tt va · tinhtoa · dk · luyen"),
        ("CHIẾN ĐẤU", "/tt pb · thap · sanboss · tm · pk"),
        ("TÔNG MÔN", "/tt cp · tui · shop · choden · trade"),
        ("BẢNG XẾP HẠNG", "/tt bxh lc · lt · vip"),
        ("BOSS", "/tt boss auto on · off"),
        ("ĐẠI CHIẾN", "/tt tm auto on · off — 20h Chủ Nhật"),
        ("CÀI ĐẶT", "/tt on · off · join · out"),
    ];
    let gw = (CW - 16.0) / 2.0;
    let gh = 92.0;
    for (i, (gtitle, gcmds)) in groups.iter().enumerate() {
        let gx = MARGIN + (i % 2) as f32 * (gw + 16.0);
        let gy = y + (i / 2) as f32 * (gh + 14.0);
        panel(&mut pm, gx, gy, gw, gh);
        txt(&mut pm, &ctx, gtitle, gx + 16.0, gy + 28.0, 15.0, true, ctx.tc.accent);
        let lines = wrap_text_lines(&ctx.fonts, "JT", 12.0, gcmds, gw - 32.0);
        let mut ly = gy + 50.0;
        for ln in lines.iter().take(2) {
            txt(&mut pm, &ctx, ln, gx + 16.0, ly, 12.0, false, ctx.pal.ink2);
            ly += 17.0;
        }
    }
    y += 4.0 * (gh + 14.0) + 6.0;
    // Ghi chú dưới
    panel(&mut pm, MARGIN, y, CW, 64.0);
    txt(
        &mut pm,
        &ctx,
        "Gõ /tt <lệnh> để bắt đầu — ví dụ: /tt join, /tt va, /tt bxh",
        MARGIN + 18.0,
        y + 26.0,
        14.0,
        false,
        ctx.pal.ink,
    );
    txt(
        &mut pm,
        &ctx,
        "Dữ liệu tính theo nhóm — mỗi nhóm một tiên giới riêng.",
        MARGIN + 18.0,
        y + 48.0,
        12.0,
        false,
        ctx.pal.mute,
    );
    footer(&mut pm, &ctx, h, "/tt — BÍ TỊCH TU TIÊN");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (b) Hồ sơ
// ---------------------------------------------------------------------------

/// `show_extra`: true → vẽ thêm panel GĐ4 (vũ khí/tông/đạo lữ), thẻ cao
/// 1180; false → layout cũ 1020 (spec cũ không có 3 field này — test
/// render.rs assert đúng (750, 1020)).
pub fn render_hoso(p: &Player, show_extra: bool) -> Result<Vec<u8>, String> {
    render_hoso_styled(p, show_extra, false)
}

/// Như `render_hoso` nhưng `flat = true` vẽ style "Aurora Flat"
/// (menuStyle 7 / "flat": true): nền phẳng, banner thật giữ nguyên
/// nhưng bỏ gradient fade dưới banner, panel phẳng + hairline, chip /
/// section title / footer mono, "Lực chiến" + EXP mono, kv label mono
/// mờ + value mono đậm. Bố cục/vị trí/kích thước giữ nguyên.
pub fn render_hoso_styled(p: &Player, show_extra: bool, flat: bool) -> Result<Vec<u8>, String> {
    let h = if show_extra { 1180 } else { 1020 };
    let (mut pm, ctx, mut y) = if flat {
        base_flat(h, "TU TIÊN · HỒ SƠ", "HỒ SƠ ĐẠO HỮU", &format!("{} — {}", p.name, p.dao_hieu))
    } else {
        base(h, "TU TIÊN · HỒ SƠ", "HỒ SƠ ĐẠO HỮU", &format!("{} — {}", p.name, p.dao_hieu))
    };
    // Avatar monogram + tên
    panel2(&mut pm, &ctx, MARGIN, y, CW, 150.0);
    let cx = MARGIN + 62.0;
    let cy = y + 75.0;
    circle(&mut pm, cx, cy, 46.0, ctx.pal.accent.a(0.25));
    ring(&mut pm, cx, cy, 46.0, ctx.pal.accent, 2.0);
    let initial = p.name.chars().next().unwrap_or('?').to_string();
    txt_c(&mut pm, &ctx, &initial, cx, cy + 13.0, 40.0, true, ctx.pal.accent);
    txt(&mut pm, &ctx, &p.name, MARGIN + 132.0, y + 44.0, 26.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &p.dao_hieu, MARGIN + 132.0, y + 72.0, 15.0, false, ctx.tc.accent);
    txt(
        &mut pm,
        &ctx,
        &format!("VIP {}", p.vip),
        MARGIN + 132.0,
        y + 100.0,
        13.0,
        true,
        ctx.pal.gold,
    );
    if flat {
        // Flat: "Lực chiến" mono đậm vàng.
        txt_r_mono(
            &mut pm,
            &ctx,
            &format!("Lực chiến {}", fmt_vi(p.luc_chien)),
            MARGIN + CW - 18.0,
            y + 44.0,
            15.0,
            true,
            ctx.pal.gold,
        );
    } else {
        txt_r(
            &mut pm,
            &ctx,
            &format!("Lực chiến {}", fmt_vi(p.luc_chien)),
            MARGIN + CW - 18.0,
            y + 44.0,
            15.0,
            true,
            ctx.pal.gold,
        );
    }
    txt_r(
        &mut pm,
        &ctx,
        &format!("{} Linh Thạch", fmt_vi(p.linh_thach)),
        MARGIN + CW - 18.0,
        y + 72.0,
        14.0,
        false,
        ctx.pal.ink2,
    );
    y += 170.0;
    // Cảnh giới + EXP
    panel2(&mut pm, &ctx, MARGIN, y, CW, 132.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "CẢNH GIỚI");
    txt(
        &mut pm,
        &ctx,
        &format!("{} — tầng {}", p.realm, p.realm_tier),
        MARGIN + 18.0,
        y + 62.0,
        22.0,
        true,
        ctx.pal.ink,
    );
    if flat {
        txt_r_mono(
            &mut pm,
            &ctx,
            &format!("EXP {}/{}", fmt_vi(p.exp), fmt_vi(p.exp_max)),
            MARGIN + CW - 18.0,
            y + 62.0,
            14.0,
            false,
            ctx.pal.ink2,
        );
    } else {
        txt_r(
            &mut pm,
            &ctx,
            &format!("EXP {}/{}", fmt_vi(p.exp), fmt_vi(p.exp_max)),
            MARGIN + CW - 18.0,
            y + 62.0,
            14.0,
            false,
            ctx.pal.ink2,
        );
    }
    bar(
        &mut pm,
        MARGIN + 18.0,
        y + 82.0,
        CW - 36.0,
        16.0,
        p.exp as f32 / p.exp_max.max(1) as f32,
        ctx.pal.accent,
    );
    y += 152.0;
    // Chỉ số
    panel2(&mut pm, &ctx, MARGIN, y, CW, 190.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "CHỈ SỐ");
    let rows = [
        ("Linh Căn", p.linh_can.as_str()),
        ("Đạo hiệu", p.dao_hieu.as_str()),
        ("Linh Thạch", &fmt_vi(p.linh_thach)),
        ("Lực chiến", &fmt_vi(p.luc_chien)),
    ];
    let mut ry = y + 54.0;
    for (i, (k, v)) in rows.iter().enumerate() {
        kv(&mut pm, &ctx, MARGIN + 18.0, MARGIN + CW - 18.0, ry, k, v);
        if i < rows.len() - 1 {
            hline(&mut pm, MARGIN + 18.0, MARGIN + CW - 18.0, ry + 12.0);
        }
        ry += 34.0;
    }
    if show_extra {
        y += 210.0;
        // GĐ4: trang bị · tông môn · đạo lữ (dùng cho cả /tt hoso và /tt soi).
        // Spec cũ không có 3 field này → hiện "Chưa…" thay vì để trống.
        let weapon = if p.weapon.is_empty() { "Chưa mặc vũ khí" } else { p.weapon.as_str() };
        let sect = if p.sect.is_empty() { "Chưa vào tông" } else { p.sect.as_str() };
        let partner = if p.partner.is_empty() { "Chưa có đạo lữ" } else { p.partner.as_str() };
        panel2(&mut pm, &ctx, MARGIN, y, CW, 156.0);
        section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "TRANG BỊ · TÔNG MÔN · ĐẠO LỮ");
        let rows2 = [
            ("Vũ khí đang mặc", weapon),
            ("Tông môn", sect),
            ("Đạo lữ", partner),
        ];
        let mut ry = y + 54.0;
        for (i, (k, v)) in rows2.iter().enumerate() {
            kv(&mut pm, &ctx, MARGIN + 18.0, MARGIN + CW - 18.0, ry, k, v);
            if i < rows2.len() - 1 {
                hline(&mut pm, MARGIN + 18.0, MARGIN + CW - 18.0, ry + 12.0);
            }
            ry += 34.0;
        }
    }
    footer(&mut pm, &ctx, h, "/tt hoso");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (c) Linh căn — Ngũ Hành
// ---------------------------------------------------------------------------

pub struct LinhCan {
    pub main: String,
    pub elements: [(&'static str, u32, &'static str); 5], // tên, %, màu hex
    pub sinh: String,
    pub khac: String,
}

impl LinhCan {
    pub fn sample() -> Self {
        LinhCan {
            main: "Hỏa Linh Căn".to_string(),
            elements: [
                ("Kim", 12, "#e8e8e8"),
                ("Mộc", 18, "#54d6a0"),
                ("Thủy", 15, "#62dcff"),
                ("Hỏa", 42, "#ff7188"),
                ("Thổ", 13, "#f3c46b"),
            ],
            sinh: "Hỏa sinh Thổ — tu Thổ nhanh hơn 20%".to_string(),
            khac: "Hỏa khắc Kim — đánh Kim yếu hơn 15%".to_string(),
        }
    }
}

pub fn render_linhcan(lc: &LinhCan) -> Result<Vec<u8>, String> {
    let h = 980u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · LINH CĂN", "LINH CĂN NGŨ HÀNH", &format!("Chủ căn: {}", lc.main));
    panel(&mut pm, MARGIN, y, CW, 330.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "NGŨ HÀNH TƯƠNG ỨNG");
    let mut ey = y + 58.0;
    for (name, pct, hex) in lc.elements.iter() {
        let col = Rgba::from_hex(hex, 1.0);
        circle(&mut pm, MARGIN + 34.0, ey - 5.0, 9.0, col);
        txt(&mut pm, &ctx, name, MARGIN + 54.0, ey, 16.0, true, ctx.pal.ink);
        bar(&mut pm, MARGIN + 130.0, ey - 13.0, CW - 240.0, 14.0, *pct as f32 / 100.0, col);
        txt_r(&mut pm, &ctx, &format!("{}%", pct), MARGIN + CW - 18.0, ey, 15.0, true, ctx.pal.ink);
        ey += 44.0;
    }
    // Vòng tròn Ngũ Hành mini: 5 chấm quanh tâm
    let ccx = MARGIN + CW - 110.0;
    let ccy = y + 285.0;
    for (i, (_, _, hex)) in lc.elements.iter().enumerate() {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * 2.0 * std::f32::consts::PI / 5.0;
        let px = ccx + a.cos() * 34.0;
        let py = ccy + a.sin() * 34.0;
        circle(&mut pm, px, py, 7.0, Rgba::from_hex(hex, 1.0));
    }
    ring(&mut pm, ccx, ccy, 34.0, Rgba::from_hex("#62dcff", 0.5), 1.0);
    txt_c(&mut pm, &ctx, "NGŨ", ccx, ccy + 5.0, 14.0, true, ctx.tc.accent);
    y += 350.0;
    panel(&mut pm, MARGIN, y, CW, 128.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "TƯƠNG SINH · TƯƠNG KHẮC");
    txt(&mut pm, &ctx, &format!("Sinh: {}", lc.sinh), MARGIN + 18.0, y + 62.0, 14.0, false, ctx.pal.green);
    txt(&mut pm, &ctx, &format!("Khắc: {}", lc.khac), MARGIN + 18.0, y + 90.0, 14.0, false, ctx.pal.red);
    footer(&mut pm, &ctx, h, "/tt linhcan");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (d) Đạo hiệu
// ---------------------------------------------------------------------------

pub struct DaoHieu {
    pub name: String,
    pub meaning: String,
    pub bonus: String,
}

impl DaoHieu {
    pub fn sample() -> Self {
        DaoHieu {
            name: "Thanh Vân Đạo Nhân".to_string(),
            meaning: "Thanh Vân — mây xanh thẳng lên trời, chí hướng phi thăng.".to_string(),
            bonus: "Tu luyện +10% EXP · Lực chiến +300".to_string(),
        }
    }
}

pub fn render_daohieu(dh: &DaoHieu) -> Result<Vec<u8>, String> {
    let h = 820u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · ĐẠO HIỆU", "ĐẠO HIỆU", "Danh xưng của đạo hữu trong tiên giới");
    panel(&mut pm, MARGIN, y, CW, 150.0);
    txt_c(&mut pm, &ctx, "«", MARGIN + CW / 2.0, y + 52.0, 30.0, true, ctx.pal.gold);
    txt_c(&mut pm, &ctx, &dh.name, MARGIN + CW / 2.0, y + 92.0, 30.0, true, ctx.tc.accent);
    txt_c(&mut pm, &ctx, "»", MARGIN + CW / 2.0, y + 132.0, 30.0, true, ctx.pal.gold);
    y += 170.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "Ý NGHĨA");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &dh.meaning, CW - 36.0);
    let mut ly = y + 56.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.ink);
        ly += 22.0;
    }
    txt(&mut pm, &ctx, &format!("Hiệu quả: {}", dh.bonus), MARGIN + 18.0, y + 92.0, 14.0, true, ctx.pal.gold);
    footer(&mut pm, &ctx, h, "/tt daohieu");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (e) Điểm danh
// ---------------------------------------------------------------------------

pub struct DiemDanh {
    pub streak: u32,
    pub today_reward: u64,
    pub week: [bool; 7],
    pub claimed_today: bool,
}

impl DiemDanh {
    pub fn sample() -> Self {
        DiemDanh {
            streak: 12,
            today_reward: 800,
            week: [true, true, true, true, true, true, false],
            claimed_today: true,
        }
    }
}

pub fn render_diemdanh(dd: &DiemDanh) -> Result<Vec<u8>, String> {
    let h = 920u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · ĐIỂM DANH", "ĐIỂM DANH MỖI NGÀY", "Điểm danh đều — Linh Thạch về tay");
    panel(&mut pm, MARGIN, y, CW, 150.0);
    txt_c(&mut pm, &ctx, &format!("{} NGÀY LIÊN TIẾP", dd.streak), MARGIN + CW / 2.0, y + 58.0, 34.0, true, ctx.tc.accent);
    txt_c(
        &mut pm,
        &ctx,
        &format!("Hôm nay: +{} Linh Thạch {}", fmt_vi(dd.today_reward), if dd.claimed_today { "— ĐÃ NHẬN" } else { "— CHƯA NHẬN" }),
        MARGIN + CW / 2.0,
        y + 98.0,
        15.0,
        false,
        if dd.claimed_today { ctx.pal.green } else { ctx.pal.gold },
    );
    txt_c(&mut pm, &ctx, "★ ★ ★", MARGIN + CW / 2.0, y + 132.0, 16.0, true, ctx.pal.gold);
    y += 170.0;
    panel(&mut pm, MARGIN, y, CW, 150.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "TUẦN NÀY");
    let days = ["T2", "T3", "T4", "T5", "T6", "T7", "CN"];
    let cell = (CW - 36.0) / 7.0;
    for (i, d) in days.iter().enumerate() {
        let cx = MARGIN + 18.0 + cell * i as f32 + cell / 2.0;
        let done = dd.week[i];
        circle(&mut pm, cx, y + 76.0, 26.0, if done { ctx.pal.green.a(0.25) } else { Rgba(255, 255, 255, 0.08) });
        ring(&mut pm, cx, y + 76.0, 26.0, if done { ctx.pal.green } else { ctx.pal.mute }, 1.5);
        txt_c(&mut pm, &ctx, if done { "✓" } else { "·" }, cx, y + 84.0, 20.0, true, if done { ctx.pal.green } else { ctx.pal.mute });
        txt_c(&mut pm, &ctx, d, cx, y + 122.0, 13.0, true, ctx.pal.ink2);
    }
    footer(&mut pm, &ctx, h, "/tt diemdanh");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (f) Bảng xếp hạng — 3 biến thể
// ---------------------------------------------------------------------------

pub fn render_bxh(kind: BxhKind, entries: &[RankEntry], me_rank: u32) -> Result<Vec<u8>, String> {
    let h = 1080u32;
    let title = format!("BẢNG XẾP HẠNG — {}", kind.label());
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · BXH", &title, "Top 10 đạo hữu mạnh nhất tiên giới");
    // Tab 3 biến thể
    let tabs = [BxhKind::LucChien, BxhKind::LinhThach, BxhKind::Vip];
    let tab_w = CW / 3.0;
    for (i, t) in tabs.iter().enumerate() {
        let tx = MARGIN + tab_w * i as f32;
        let active = *t == kind;
        if active {
            fill_round_rect(&mut pm, tx, y, tab_w - 8.0, 38.0, 10.0, ctx.pal.accent.a(0.25));
            stroke_round_rect(&mut pm, tx, y, tab_w - 8.0, 38.0, 10.0, ctx.pal.accent, 1.2);
        } else {
            fill_round_rect(&mut pm, tx, y, tab_w - 8.0, 38.0, 10.0, Rgba(255, 255, 255, 0.06));
        }
        txt_c(
            &mut pm,
            &ctx,
            t.label(),
            tx + (tab_w - 8.0) / 2.0,
            y + 25.0,
            13.0,
            true,
            if active { ctx.pal.accent } else { ctx.pal.mute },
        );
    }
    y += 56.0;
    panel(&mut pm, MARGIN, y, CW, 520.0);
    let mut ry = y + 30.0;
    for (i, e) in entries.iter().enumerate() {
        let medal = match e.rank {
            1 => ("1", ctx.pal.gold),
            2 => ("2", Rgba::from_hex("#dfe7ef", 1.0)),
            3 => ("3", Rgba::from_hex("#e09a5f", 1.0)),
            _ => ("", ctx.pal.mute),
        };
        if e.rank <= 3 {
            circle(&mut pm, MARGIN + 36.0, ry - 5.0, 16.0, medal.1.a(0.25));
            txt_c(&mut pm, &ctx, medal.0, MARGIN + 36.0, ry + 1.0, 15.0, true, medal.1);
        } else {
            txt_c(&mut pm, &ctx, &format!("{}", e.rank), MARGIN + 36.0, ry + 1.0, 15.0, true, ctx.pal.mute);
        }
        let name_col = if e.rank == 1 { ctx.tc.accent } else { ctx.pal.ink };
        txt(&mut pm, &ctx, &e.name, MARGIN + 64.0, ry, 16.0, e.rank <= 3, name_col);
        txt_r(&mut pm, &ctx, &e.value, MARGIN + CW - 18.0, ry, 15.0, true, ctx.pal.gold);
        if i < entries.len() - 1 {
            hline(&mut pm, MARGIN + 18.0, MARGIN + CW - 18.0, ry + 14.0);
        }
        ry += 48.0;
    }
    let me_line = if me_rank == 0 {
        "Bạn chưa có hạng trong bảng này — tu luyện rồi quay lại!".to_string()
    } else {
        format!("Hạng của bạn: #{} — cố lên, sắp lọt top 10!", me_rank)
    };
    txt_c(
        &mut pm,
        &ctx,
        &me_line,
        MARGIN + CW / 2.0,
        y + 492.0,
        13.0,
        false,
        ctx.pal.ink2,
    );
    footer(&mut pm, &ctx, h, &format!("/tt bxh {}", kind.file_suffix()));
    png(&pm)
}

pub fn sample_bxh(kind: BxhKind) -> Vec<RankEntry> {
    let names = ["Wuang", "Tiểu Bạch", "Kiếm Tôn", "Hỏa Vân", "Băng Tâm", "Lôi Đình", "Thanh Phong", "Minh Nguyệt", "Hắc Long", "Tử Vi"];
    names
        .iter()
        .enumerate()
        .map(|(i, n)| RankEntry {
            rank: (i + 1) as u32,
            name: n.to_string(),
            value: match kind {
                BxhKind::LucChien => fmt_vi(24_800 - (i as u64) * 1_700),
                BxhKind::LinhThach => format!("{} LT", fmt_vi(320_000 - (i as u64) * 24_000)),
                BxhKind::Vip => format!("VIP {}", 9 - i.min(8)),
            },
        })
        .collect()
}

// ---------------------------------------------------------------------------
// (g) Vượt ải
// ---------------------------------------------------------------------------

pub struct VuotAi {
    pub zone: String,
    pub monster: String,
    pub monster_power: u64,
    pub reward_exp: u64,
    pub reward_lt: u64,
    pub win: bool,
    pub rounds: u32,
}

impl VuotAi {
    pub fn sample() -> Self {
        VuotAi {
            zone: "Ải 12 — Rừng U Minh".to_string(),
            monster: "U Minh Lang Vương".to_string(),
            monster_power: 7_900,
            reward_exp: 1_200,
            reward_lt: 450,
            win: true,
            rounds: 5,
        }
    }
}

pub fn render_vuotai(v: &VuotAi) -> Result<Vec<u8>, String> {
    let h = 960u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · VƯỢT ẢI", "VƯỢT ẢI", &v.zone);
    panel(&mut pm, MARGIN, y, CW, 190.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "QUÁI THỦ");
    txt(&mut pm, &ctx, &v.monster, MARGIN + 18.0, y + 66.0, 24.0, true, ctx.pal.red);
    txt(&mut pm, &ctx, &format!("Lực chiến {}", fmt_vi(v.monster_power)), MARGIN + 18.0, y + 96.0, 15.0, false, ctx.pal.ink2);
    // HP quái còn 0 khi thắng / 35% khi thua
    let hp_left = if v.win { 0.0 } else { 0.35 };
    txt(&mut pm, &ctx, "HP", MARGIN + 18.0, y + 132.0, 13.0, true, ctx.pal.mute);
    bar(&mut pm, MARGIN + 60.0, y + 120.0, CW - 120.0, 14.0, hp_left, ctx.pal.red);
    txt_r(&mut pm, &ctx, &format!("{}%", (hp_left * 100.0) as u32), MARGIN + CW - 18.0, y + 132.0, 13.0, true, ctx.pal.red);
    y += 210.0;
    // Kết quả
    let (res, res_col) = if v.win { ("CHIẾN THẮNG", ctx.pal.green) } else { ("THẤT BẠI", ctx.pal.red) };
    panel(&mut pm, MARGIN, y, CW, 150.0);
    txt_c(&mut pm, &ctx, res, MARGIN + CW / 2.0, y + 52.0, 32.0, true, res_col);
    txt_c(
        &mut pm,
        &ctx,
        &format!("Vượt ải trong {} hiệp — {}/{}", v.rounds, v.zone, if v.win { "đã qua" } else { "chưa qua" }),
        MARGIN + CW / 2.0,
        y + 88.0,
        14.0,
        false,
        ctx.pal.ink2,
    );
    txt_c(
        &mut pm,
        &ctx,
        &format!("Thưởng: +{} EXP · +{} Linh Thạch", fmt_vi(v.reward_exp), fmt_vi(v.reward_lt)),
        MARGIN + CW / 2.0,
        y + 120.0,
        15.0,
        true,
        ctx.pal.gold,
    );
    footer(&mut pm, &ctx, h, "/tt va");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (h) Tĩnh tọa
// ---------------------------------------------------------------------------

pub struct TinhToa {
    pub hours: u32,
    pub exp_gained: u64,
    pub rate_per_hour: u64,
}

impl TinhToa {
    pub fn sample() -> Self {
        TinhToa { hours: 4, exp_gained: 960, rate_per_hour: 240 }
    }
}

pub fn render_tinhtoa(t: &TinhToa) -> Result<Vec<u8>, String> {
    let h = 860u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · TĨNH TỌA", "TĨNH TỌA TU LUYỆN", "Ngồi thiền nạp linh khí — càng lâu càng nhiều EXP");
    panel(&mut pm, MARGIN, y, CW, 190.0);
    // Vòng thiền: 3 vòng tròn đồng tâm
    let ccx = MARGIN + 90.0;
    let ccy = y + 95.0;
    ring(&mut pm, ccx, ccy, 62.0, ctx.pal.accent.a(0.5), 1.5);
    ring(&mut pm, ccx, ccy, 44.0, ctx.pal.accent.a(0.7), 1.5);
    circle(&mut pm, ccx, ccy, 26.0, ctx.pal.accent.a(0.25));
    txt_c(&mut pm, &ctx, "THIỀN", ccx, ccy + 5.0, 13.0, true, ctx.pal.accent);
    txt(&mut pm, &ctx, &format!("{} giờ tĩnh tọa", t.hours), MARGIN + 190.0, y + 62.0, 24.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &format!("{} EXP / giờ", fmt_vi(t.rate_per_hour)), MARGIN + 190.0, y + 94.0, 15.0, false, ctx.pal.ink2);
    txt(&mut pm, &ctx, "Linh khí đang tụ lại...", MARGIN + 190.0, y + 124.0, 14.0, false, ctx.tc.accent);
    y += 210.0;
    panel(&mut pm, MARGIN, y, CW, 96.0);
    txt_c(&mut pm, &ctx, &format!("+{} EXP", fmt_vi(t.exp_gained)), MARGIN + CW / 2.0, y + 48.0, 30.0, true, ctx.pal.green);
    txt_c(&mut pm, &ctx, "Đã cộng vào cảnh giới của bạn", MARGIN + CW / 2.0, y + 76.0, 13.0, false, ctx.pal.mute);
    footer(&mut pm, &ctx, h, "/tt tinhtoa");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (i) Độ kiếp
// ---------------------------------------------------------------------------

pub struct DoKiep {
    pub old_realm: String,
    pub new_realm: String,
    pub success: bool,
    pub strikes: u32,
}

impl DoKiep {
    pub fn sample() -> Self {
        DoKiep {
            old_realm: "Luyện Khí tầng 9".to_string(),
            new_realm: "Trúc Cơ tầng 1".to_string(),
            success: true,
            strikes: 9,
        }
    }
}

pub fn render_dokiep(d: &DoKiep) -> Result<Vec<u8>, String> {
    let h = 980u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · ĐỘ KIẾP", "ĐỘ KIẾP", "Chín đạo thiên lôi — một bước lên trời");
    // Sét: tia zigzag vàng
    let mut pb = PathBuilder::new();
    let bx = MARGIN + CW / 2.0;
    pb.move_to(bx - 18.0, y + 6.0);
    pb.line_to(bx + 8.0, y + 52.0);
    pb.line_to(bx - 10.0, y + 52.0);
    pb.line_to(bx + 22.0, y + 108.0);
    if let Some(p) = pb.finish() {
        fill_path(&mut pm, &p, Rgba::from_hex("#ffd94d", 0.95));
        stroke_path(&mut pm, &p, Rgba::from_hex("#fff3b0", 0.9), 1.5);
    }
    radial_glow(&mut pm, bx, y + 60.0, 90.0, Rgba::from_hex("#ffd94d", 0.30));
    txt_c(&mut pm, &ctx, &format!("{} đạo thiên lôi", d.strikes), MARGIN + CW / 2.0, y + 138.0, 14.0, false, ctx.pal.gold);
    y += 160.0;
    // Cảnh giới cũ -> mới
    panel(&mut pm, MARGIN, y, CW, 120.0);
    txt_c(&mut pm, &ctx, &d.old_realm, MARGIN + CW / 2.0 - 170.0, y + 62.0, 20.0, true, ctx.pal.ink2);
    txt_c(&mut pm, &ctx, "→", MARGIN + CW / 2.0, y + 66.0, 30.0, true, ctx.pal.accent);
    txt_c(&mut pm, &ctx, &d.new_realm, MARGIN + CW / 2.0 + 170.0, y + 62.0, 20.0, true, ctx.tc.accent);
    y += 140.0;
    let (res, col) = if d.success { ("ĐỘ KIẾP THÀNH CÔNG", ctx.pal.green) } else { ("ĐỘ KIẾP THẤT BẠI", ctx.pal.red) };
    panel(&mut pm, MARGIN, y, CW, 110.0);
    txt_c(&mut pm, &ctx, res, MARGIN + CW / 2.0, y + 52.0, 28.0, true, col);
    txt_c(
        &mut pm,
        &ctx,
        if d.success { "Thiên đạo đã công nhận — cảnh giới tăng!" } else { "Kiếp lôi quá mạnh — tu vi tổn hao, thử lại sau" },
        MARGIN + CW / 2.0,
        y + 86.0,
        13.0,
        false,
        ctx.pal.ink2,
    );
    footer(&mut pm, &ctx, h, "/tt dk");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (j) Luyện đan · (k) Đúc khí · (l) Cường hóa — chung 1 khung "lò / rèn"
// ---------------------------------------------------------------------------

pub struct CheTao {
    pub kind: &'static str, // "Luyện Đan" | "Đúc Khí" | "Cường Hóa"
    pub item: String,
    pub from: String,
    pub to: String,
    pub materials: String,
    pub success_rate: u32,
    pub success: bool,
    pub cmd: &'static str,
}

impl CheTao {
    pub fn luyen_dan() -> Self {
        CheTao {
            kind: "Luyện Đan",
            item: "Tụ Linh Đan (Thượng phẩm)".to_string(),
            from: "3 dược liệu".to_string(),
            to: "1 viên đan".to_string(),
            materials: "Linh Chi 500 năm ×2 · Tuyết Liên ×1 · Hỏa Diễm Thảo ×3".to_string(),
            success_rate: 78,
            success: true,
            cmd: "/tt luyen",
        }
    }
    pub fn duc_khi() -> Self {
        CheTao {
            kind: "Đúc Khí",
            item: "Thanh Vân Kiếm (Cực phẩm)".to_string(),
            from: "Phôi kiếm".to_string(),
            to: "Phi kiếm".to_string(),
            materials: "Huyền Thiết ×5 · Tinh Kim ×2 · Lôi Tinh ×1".to_string(),
            success_rate: 64,
            success: true,
            cmd: "/tt duc",
        }
    }
    pub fn cuong_hoa() -> Self {
        CheTao {
            kind: "Cường Hóa",
            item: "Thanh Vân Kiếm".to_string(),
            from: "+6".to_string(),
            to: "+7".to_string(),
            materials: "Cường Hóa Thạch ×4 · 2.000 Linh Thạch".to_string(),
            success_rate: 55,
            success: true,
            cmd: "/tt ch",
        }
    }
}

pub fn render_chetao(c: &CheTao) -> Result<Vec<u8>, String> {
    let h = 940u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · CHẾ TẠO", c.kind, &c.item);
    // Lò: vòng lửa — 3 vòng đồng tâm cam/vàng
    let ccx = MARGIN + 90.0;
    let ccy = y + 78.0;
    ring(&mut pm, ccx, ccy, 58.0, Rgba::from_hex("#ff9a3d", 0.7), 2.0);
    ring(&mut pm, ccx, ccy, 42.0, Rgba::from_hex("#ffd94d", 0.8), 2.0);
    circle(&mut pm, ccx, ccy, 24.0, Rgba::from_hex("#ff6b35", 0.55));
    txt_c(&mut pm, &ctx, "LÒ", ccx, ccy + 6.0, 15.0, true, Rgba::from_hex("#ffd94d", 1.0));
    txt(&mut pm, &ctx, &c.item, MARGIN + 180.0, y + 52.0, 22.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &format!("{} → {}", c.from, c.to), MARGIN + 180.0, y + 84.0, 15.0, false, ctx.tc.accent);
    txt(&mut pm, &ctx, &format!("Tỉ lệ thành công: {}%", c.success_rate), MARGIN + 180.0, y + 112.0, 14.0, false, ctx.pal.ink2);
    y += 180.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "NGUYÊN LIỆU");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &c.materials, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.ink);
        ly += 22.0;
    }
    y += 138.0;
    let (res, col) = if c.success { ("THÀNH CÔNG", ctx.pal.green) } else { ("THẤT BẠI", ctx.pal.red) };
    panel(&mut pm, MARGIN, y, CW, 96.0);
    txt_c(&mut pm, &ctx, res, MARGIN + CW / 2.0, y + 46.0, 26.0, true, col);
    let ok_msg = format!("Đã nhận: {}", c.item);
    let fail_msg = "Nguyên liệu đã mất một nửa — thử lại nhé";
    txt_c(
        &mut pm,
        &ctx,
        if c.success { &ok_msg } else { fail_msg },
        MARGIN + CW / 2.0,
        y + 76.0,
        13.0,
        false,
        ctx.pal.ink2,
    );
    footer(&mut pm, &ctx, h, c.cmd);
    png(&pm)
}

// ---------------------------------------------------------------------------
// (m) Pet
// ---------------------------------------------------------------------------

pub struct Pet {
    pub name: String,
    pub kind: String,
    pub level: u32,
    pub element: String,
    pub skill: String,
    pub power: u64,
}

impl Pet {
    pub fn sample() -> Self {
        Pet {
            name: "Tiểu Hỏa Hồ".to_string(),
            kind: "Hỏa Hồ — Linh Thú".to_string(),
            level: 15,
            element: "Hỏa".to_string(),
            skill: "Hỏa Cầu Thuật — gây 1.200 sát thương lửa".to_string(),
            power: 3_400,
        }
    }
}

pub fn render_pet(p: &Pet) -> Result<Vec<u8>, String> {
    let h = 940u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · LINH THÚ", "LINH THÚ", &p.kind);
    panel(&mut pm, MARGIN, y, CW, 170.0);
    // Pet: mặt hồ ly vẽ vector — tai tam giác + mặt tròn + mắt
    let ccx = MARGIN + 78.0;
    let ccy = y + 88.0;
    let mut ear_l = PathBuilder::new();
    ear_l.move_to(ccx - 34.0, ccy - 22.0);
    ear_l.line_to(ccx - 26.0, ccy - 52.0);
    ear_l.line_to(ccx - 6.0, ccy - 30.0);
    ear_l.close();
    if let Some(ep) = ear_l.finish() {
        fill_path(&mut pm, &ep, Rgba::from_hex("#ff9a3d", 1.0));
    }
    let mut ear_r = PathBuilder::new();
    ear_r.move_to(ccx + 34.0, ccy - 22.0);
    ear_r.line_to(ccx + 26.0, ccy - 52.0);
    ear_r.line_to(ccx + 6.0, ccy - 30.0);
    ear_r.close();
    if let Some(ep) = ear_r.finish() {
        fill_path(&mut pm, &ep, Rgba::from_hex("#ff9a3d", 1.0));
    }
    circle(&mut pm, ccx, ccy, 36.0, Rgba::from_hex("#ffb347", 1.0));
    circle(&mut pm, ccx - 13.0, ccy - 6.0, 4.0, Rgba::from_hex("#1a1a2e", 1.0));
    circle(&mut pm, ccx + 13.0, ccy - 6.0, 4.0, Rgba::from_hex("#1a1a2e", 1.0));
    circle(&mut pm, ccx, ccy + 14.0, 5.0, Rgba::from_hex("#ff6b81", 1.0));
    txt(&mut pm, &ctx, &p.name, MARGIN + 150.0, y + 58.0, 26.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &format!("Cấp {} · Hệ {}", p.level, p.element), MARGIN + 150.0, y + 90.0, 15.0, false, ctx.tc.accent);
    txt(&mut pm, &ctx, &format!("Lực chiến {}", fmt_vi(p.power)), MARGIN + 150.0, y + 120.0, 15.0, false, ctx.pal.ink2);
    y += 190.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "KỸ NĂNG");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &p.skill, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.ink);
        ly += 22.0;
    }
    footer(&mut pm, &ctx, h, "/tt pet");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (n) Phụ bản · (o) Tháp — chung khung "cửa ải"
// ---------------------------------------------------------------------------

pub struct CuaAi {
    pub kind: &'static str, // "Phụ Bản" | "Vạn Ma Tháp"
    pub name: String,
    pub floor: u32,
    pub max_floor: u32,
    pub monster: String,
    pub reward: String,
    pub cmd: &'static str,
}

impl CuaAi {
    pub fn phuban() -> Self {
        CuaAi {
            kind: "Phụ Bản",
            name: "U Minh Động — Phụ bản ngày".to_string(),
            floor: 3,
            max_floor: 5,
            monster: "U Minh Quỷ Vương".to_string(),
            reward: "2.000 EXP · 800 Linh Thạch · Rương U Minh".to_string(),
            cmd: "/tt pb",
        }
    }
    pub fn thap() -> Self {
        CuaAi {
            kind: "Vạn Ma Tháp",
            name: "Vạn Ma Tháp".to_string(),
            floor: 27,
            max_floor: 100,
            monster: "Ma Tướng tầng 27".to_string(),
            reward: "5.000 EXP · 1.500 Linh Thạch · Ma Hạch".to_string(),
            cmd: "/tt thap",
        }
    }
}

pub fn render_cuaai(c: &CuaAi) -> Result<Vec<u8>, String> {
    let h = 960u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · CỬA ẢI", c.kind, &c.name);
    panel(&mut pm, MARGIN, y, CW, 170.0);
    // Tháp mini: 5 tầng xếp chồng
    let tx = MARGIN + 66.0;
    for i in 0..5 {
        let w = 92.0 - i as f32 * 12.0;
        let ty = y + 138.0 - i as f32 * 24.0;
        fill_round_rect(
            &mut pm,
            tx - w / 2.0,
            ty,
            w,
            20.0,
            4.0,
            if i < 3 { ctx.pal.accent.a(0.55) } else { Rgba(255, 255, 255, 0.14) },
        );
    }
    txt(
        &mut pm,
        &ctx,
        &format!("Tầng {}/{}", c.floor, c.max_floor),
        MARGIN + 150.0,
        y + 58.0,
        28.0,
        true,
        ctx.tc.accent,
    );
    txt(&mut pm, &ctx, &format!("Quái thủ: {}", c.monster), MARGIN + 150.0, y + 92.0, 15.0, false, ctx.pal.ink);
    bar(
        &mut pm,
        MARGIN + 150.0,
        y + 112.0,
        CW - 168.0,
        14.0,
        c.floor as f32 / c.max_floor.max(1) as f32,
        ctx.pal.accent,
    );
    y += 190.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "THƯỞNG VƯỢT ẢI");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &c.reward, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.gold);
        ly += 22.0;
    }
    y += 138.0;
    panel(&mut pm, MARGIN, y, CW, 64.0);
    txt_c(&mut pm, &ctx, "Gõ /tt va để khiêu chiến tầng tiếp theo", MARGIN + CW / 2.0, y + 40.0, 14.0, false, ctx.pal.ink2);
    footer(&mut pm, &ctx, h, c.cmd);
    png(&pm)
}

// ---------------------------------------------------------------------------
// (p) Boss
// ---------------------------------------------------------------------------

pub struct Boss {
    pub name: String,
    pub hp_pct: f32,
    pub reward: String,
    pub time_left: String,
    pub location: String,
}

impl Boss {
    pub fn sample() -> Self {
        Boss {
            name: "Cửu Vĩ Thiên Hồ".to_string(),
            hp_pct: 0.62,
            reward: "10.000 Linh Thạch · Thiên Hồ Đan · Rương Truyền Thuyết".to_string(),
            time_left: "Còn 14 phút".to_string(),
            location: "Hồ Tiên — khu vực trung tâm".to_string(),
        }
    }
}

pub fn render_boss(b: &Boss) -> Result<Vec<u8>, String> {
    let h = 1000u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · BOSS", "BOSS XUẤT HIỆN", &b.name);
    panel(&mut pm, MARGIN, y, CW, 210.0);
    // Boss: bóng đen + 2 mắt đỏ phát sáng
    let ccx = MARGIN + 92.0;
    let ccy = y + 96.0;
    radial_glow(&mut pm, ccx, ccy, 80.0, Rgba::from_hex("#ff2d55", 0.28));
    circle(&mut pm, ccx, ccy, 52.0, Rgba::from_hex("#1a0b1e", 1.0));
    ring(&mut pm, ccx, ccy, 52.0, ctx.pal.red, 2.0);
    circle(&mut pm, ccx - 18.0, ccy - 10.0, 7.0, Rgba::from_hex("#ff2d55", 1.0));
    circle(&mut pm, ccx + 18.0, ccy - 10.0, 7.0, Rgba::from_hex("#ff2d55", 1.0));
    txt(&mut pm, &ctx, &b.name, MARGIN + 180.0, y + 58.0, 26.0, true, ctx.pal.red);
    txt(&mut pm, &ctx, &b.location, MARGIN + 180.0, y + 90.0, 14.0, false, ctx.pal.ink2);
    txt(&mut pm, &ctx, &b.time_left, MARGIN + 180.0, y + 118.0, 14.0, true, ctx.pal.gold);
    txt(&mut pm, &ctx, "HP", MARGIN + 18.0, y + 168.0, 13.0, true, ctx.pal.mute);
    bar(&mut pm, MARGIN + 60.0, y + 156.0, CW - 120.0, 16.0, b.hp_pct, ctx.pal.red);
    txt_r(&mut pm, &ctx, &format!("{}%", (b.hp_pct * 100.0) as u32), MARGIN + CW - 18.0, y + 168.0, 13.0, true, ctx.pal.red);
    y += 230.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "THƯỞNG HẠ BOSS");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &b.reward, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.gold);
        ly += 22.0;
    }
    footer(&mut pm, &ctx, h, "/tt sanboss");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (q) Tông môn
// ---------------------------------------------------------------------------

pub struct TongMon {
    pub name: String,
    pub level: u32,
    pub members: u32,
    pub max_members: u32,
    pub contribution: u64,
    pub leader: String,
}

impl TongMon {
    pub fn sample() -> Self {
        TongMon {
            name: "Thanh Vân Tông".to_string(),
            level: 5,
            members: 32,
            max_members: 50,
            contribution: 8_600,
            leader: "Wuang".to_string(),
        }
    }
}

pub fn render_tongmon(t: &TongMon) -> Result<Vec<u8>, String> {
    let h = 960u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · TÔNG MÔN", "TÔNG MÔN", &t.name);
    panel(&mut pm, MARGIN, y, CW, 150.0);
    // Cờ tông: hình chữ nhật + chữ
    fill_round_rect(&mut pm, MARGIN + 18.0, y + 26.0, 96.0, 96.0, 12.0, ctx.pal.accent.a(0.20));
    stroke_round_rect(&mut pm, MARGIN + 18.0, y + 26.0, 96.0, 96.0, 12.0, ctx.pal.accent, 1.5);
    txt_c(&mut pm, &ctx, "TÔNG", MARGIN + 66.0, y + 74.0, 20.0, true, ctx.pal.accent);
    txt_c(&mut pm, &ctx, "★", MARGIN + 66.0, y + 104.0, 16.0, true, ctx.pal.gold);
    txt(&mut pm, &ctx, &t.name, MARGIN + 132.0, y + 56.0, 26.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &format!("Cấp {} · Tông chủ: {}", t.level, t.leader), MARGIN + 132.0, y + 88.0, 15.0, false, ctx.tc.accent);
    txt(&mut pm, &ctx, &format!("Thành viên: {}/{}", t.members, t.max_members), MARGIN + 132.0, y + 118.0, 14.0, false, ctx.pal.ink2);
    y += 170.0;
    panel(&mut pm, MARGIN, y, CW, 150.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "ĐÓNG GÓP");
    txt(&mut pm, &ctx, &format!("{} điểm cống hiến", fmt_vi(t.contribution)), MARGIN + 18.0, y + 62.0, 20.0, true, ctx.pal.ink);
    bar(&mut pm, MARGIN + 18.0, y + 84.0, CW - 36.0, 14.0, t.members as f32 / t.max_members.max(1) as f32, ctx.pal.green);
    txt(&mut pm, &ctx, "Tiến độ tuyển thành viên", MARGIN + 18.0, y + 122.0, 13.0, false, ctx.pal.mute);
    footer(&mut pm, &ctx, h, "/tt tm");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (r) Công pháp
// ---------------------------------------------------------------------------

pub struct CongPhap {
    pub name: String,
    pub tier: u32,
    pub max_tier: u32,
    pub effect: String,
    pub element: String,
}

impl CongPhap {
    pub fn sample() -> Self {
        CongPhap {
            name: "Thanh Vân Kiếm Quyết".to_string(),
            tier: 4,
            max_tier: 9,
            effect: "Kiếm khí +40% sát thương · Tốc độ xuất chiêu +15%".to_string(),
            element: "Phong".to_string(),
        }
    }
}

pub fn render_congphap(c: &CongPhap) -> Result<Vec<u8>, String> {
    let h = 900u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · CÔNG PHÁP", "CÔNG PHÁP", &c.name);
    panel(&mut pm, MARGIN, y, CW, 170.0);
    // Sách: hình chữ nhật + gáy + chữ
    fill_round_rect(&mut pm, MARGIN + 18.0, y + 22.0, 88.0, 124.0, 8.0, Rgba::from_hex("#f3c46b", 0.22));
    stroke_round_rect(&mut pm, MARGIN + 18.0, y + 22.0, 88.0, 124.0, 8.0, ctx.pal.gold, 1.5);
    fill_rect(&mut pm, MARGIN + 30.0, y + 22.0, 3.0, 124.0, ctx.pal.gold.a(0.6));
    txt_c(&mut pm, &ctx, "KIẾM", MARGIN + 66.0, y + 82.0, 22.0, true, ctx.pal.gold);
    txt_c(&mut pm, &ctx, "QUYẾT", MARGIN + 66.0, y + 112.0, 22.0, true, ctx.pal.gold);
    txt(&mut pm, &ctx, &c.name, MARGIN + 124.0, y + 56.0, 24.0, true, ctx.pal.ink);
    txt(&mut pm, &ctx, &format!("Hệ {} · Tầng {}/{}", c.element, c.tier, c.max_tier), MARGIN + 124.0, y + 88.0, 15.0, false, ctx.tc.accent);
    // Tầng: 9 chấm, tầng đã luyện sáng
    let mut dx = MARGIN + 124.0;
    for i in 0..c.max_tier {
        circle(&mut pm, dx + 8.0, y + 122.0, 7.0, if i < c.tier { ctx.pal.accent } else { Rgba(255, 255, 255, 0.15) });
        dx += 22.0;
    }
    y += 190.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "HIỆU QUẢ");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &c.effect, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.ink);
        ly += 22.0;
    }
    footer(&mut pm, &ctx, h, "/tt cp");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (s) Túi đồ
// ---------------------------------------------------------------------------

pub fn render_tui(items: &[Item], used: u32, cap: u32) -> Result<Vec<u8>, String> {
    let h = 1020u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · TÚI ĐỒ", "TÚI ĐỒ", &format!("Đã dùng {}/{} ô", used, cap));
    bar(&mut pm, MARGIN, y, CW, 14.0, used as f32 / cap.max(1) as f32, ctx.pal.accent);
    y += 34.0;
    // Lưới 4 cột x 3 hàng
    let cols = 4;
    let cell_w = (CW - 3.0 * 12.0) / cols as f32;
    let cell_h = 118.0;
    for (i, it) in items.iter().enumerate().take(12) {
        let gx = MARGIN + (i % cols) as f32 * (cell_w + 12.0);
        let gy = y + (i / cols) as f32 * (cell_h + 12.0);
        panel(&mut pm, gx, gy, cell_w, cell_h);
        let (rc, rlabel) = match it.rarity.as_str() {
            "Truyền Thuyết" => (Rgba::from_hex("#ff9a3d", 1.0), "TT"),
            "Cực phẩm" => (Rgba::from_hex("#b69cff", 1.0), "CP"),
            "Thượng phẩm" => (ctx.pal.accent, "TP"),
            _ => (ctx.pal.mute, "TH"),
        };
        fill_round_rect(&mut pm, gx + 14.0, gy + 12.0, 44.0, 44.0, 10.0, rc.a(0.22));
        stroke_round_rect(&mut pm, gx + 14.0, gy + 12.0, 44.0, 44.0, 10.0, rc, 1.2);
        txt_c(&mut pm, &ctx, &it.tag, gx + 36.0, gy + 42.0, 16.0, true, rc);
        txt(&mut pm, &ctx, &it.name, gx + 66.0, gy + 30.0, 13.0, true, ctx.pal.ink);
        txt(&mut pm, &ctx, rlabel, gx + 66.0, gy + 50.0, 11.0, false, rc);
        txt_r(&mut pm, &ctx, &format!("x{}", it.qty), gx + cell_w - 12.0, gy + 84.0, 14.0, true, ctx.pal.gold);
    }
    footer(&mut pm, &ctx, h, "/tt tui");
    png(&pm)
}

pub fn sample_tui() -> Vec<Item> {
    vec![
        Item { name: "Tụ Linh Đan".to_string(), qty: 12, tag: "Đan".to_string(), rarity: "Thượng phẩm".to_string() },
        Item { name: "Thanh Vân Kiếm".to_string(), qty: 1, tag: "Kiếm".to_string(), rarity: "Cực phẩm".to_string() },
        Item { name: "Linh Chi 500 năm".to_string(), qty: 8, tag: "Dược".to_string(), rarity: "Thượng phẩm".to_string() },
        Item { name: "Cường Hóa Thạch".to_string(), qty: 25, tag: "Đá".to_string(), rarity: "Thường".to_string() },
        Item { name: "Huyền Thiết".to_string(), qty: 5, tag: "Kim".to_string(), rarity: "Thường".to_string() },
        Item { name: "Thiên Hồ Đan".to_string(), qty: 2, tag: "Đan".to_string(), rarity: "Truyền Thuyết".to_string() },
        Item { name: "Tuyết Liên".to_string(), qty: 4, tag: "Dược".to_string(), rarity: "Thượng phẩm".to_string() },
        Item { name: "Ma Hạch".to_string(), qty: 3, tag: "Hạch".to_string(), rarity: "Cực phẩm".to_string() },
        Item { name: "Lôi Tinh".to_string(), qty: 6, tag: "Tinh".to_string(), rarity: "Thường".to_string() },
        Item { name: "Bùa Hộ Thân".to_string(), qty: 9, tag: "Bùa".to_string(), rarity: "Thường".to_string() },
        Item { name: "Rương U Minh".to_string(), qty: 1, tag: "Rương".to_string(), rarity: "Cực phẩm".to_string() },
        Item { name: "Ngọc Bội".to_string(), qty: 1, tag: "Ngọc".to_string(), rarity: "Truyền Thuyết".to_string() },
    ]
}

// ---------------------------------------------------------------------------
// (t) Shop / Chợ đen
// ---------------------------------------------------------------------------

pub fn render_shop(items: &[ShopItem], balance: u64, title: &str, foot: &str) -> Result<Vec<u8>, String> {
    let h = 1020u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · SHOP", title, &format!("Số dư: {} Linh Thạch", fmt_vi(balance)));
    panel(&mut pm, MARGIN, y, CW, 480.0);
    let mut ry = y + 30.0;
    for (i, it) in items.iter().enumerate() {
        fill_round_rect(&mut pm, MARGIN + 18.0, ry - 16.0, 44.0, 44.0, 10.0, ctx.pal.gold.a(0.20));
        stroke_round_rect(&mut pm, MARGIN + 18.0, ry - 16.0, 44.0, 44.0, 10.0, ctx.pal.gold, 1.2);
        txt_c(&mut pm, &ctx, &it.tag, MARGIN + 40.0, ry + 14.0, 16.0, true, ctx.pal.gold);
        txt(&mut pm, &ctx, &it.name, MARGIN + 74.0, ry, 16.0, true, ctx.pal.ink);
        txt(&mut pm, &ctx, &it.desc, MARGIN + 74.0, ry + 22.0, 12.0, false, ctx.pal.ink2);
        txt_r(&mut pm, &ctx, &format!("{} LT", fmt_vi(it.price)), MARGIN + CW - 18.0, ry, 15.0, true, ctx.pal.gold);
        if i < items.len() - 1 {
            hline(&mut pm, MARGIN + 18.0, MARGIN + CW - 18.0, ry + 36.0);
        }
        ry += 66.0;
    }
    y += 500.0;
    panel(&mut pm, MARGIN, y, CW, 56.0);
    txt_c(&mut pm, &ctx, foot, MARGIN + CW / 2.0, y + 35.0, 13.0, false, ctx.pal.ink2);
    footer(&mut pm, &ctx, h, "/tt shop");
    png(&pm)
}

pub fn sample_shop() -> Vec<ShopItem> {
    vec![
        ShopItem { name: "Tụ Linh Đan".to_string(), price: 1_200, desc: "Hồi 500 EXP ngay lập tức".to_string(), tag: "Đan".to_string() },
        ShopItem { name: "Cường Hóa Thạch".to_string(), price: 800, desc: "Cường hóa trang bị +1".to_string(), tag: "Đá".to_string() },
        ShopItem { name: "Bùa Hộ Thân".to_string(), price: 2_500, desc: "Chống thất bại độ kiếp 1 lần".to_string(), tag: "Bùa".to_string() },
        ShopItem { name: "Huyền Thiết".to_string(), price: 3_000, desc: "Nguyên liệu đúc khí cao cấp".to_string(), tag: "Kim".to_string() },
        ShopItem { name: "Thiên Hồ Đan".to_string(), price: 15_000, desc: "Đan truyền thuyết — EXP x3 trong 1 giờ".to_string(), tag: "Đan".to_string() },
        ShopItem { name: "Rương U Minh".to_string(), price: 9_999, desc: "Mở ngẫu nhiên vật phẩm hiếm".to_string(), tag: "Rương".to_string() },
    ]
}

// ---------------------------------------------------------------------------
// (u) PK
// ---------------------------------------------------------------------------

pub fn render_pk(p1: &Player, p2: &Player, winner: u8, rounds: u32, reward: &str) -> Result<Vec<u8>, String> {
    let h = 960u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · PK", "ĐẤU TRƯỜNG PK", "Kẻ thắng làm vua — kẻ thua mất Linh Thạch");
    // 2 đấu thủ đối đầu
    panel(&mut pm, MARGIN, y, CW, 210.0);
    let left_cx = MARGIN + 150.0;
    let right_cx = MARGIN + CW - 150.0;
    let cy = y + 78.0;
    for (cx, p, win) in [(left_cx, p1, winner == 1), (right_cx, p2, winner == 2)] {
        circle(&mut pm, cx, cy, 48.0, if win { ctx.pal.gold.a(0.30) } else { Rgba(255, 255, 255, 0.08) });
        ring(&mut pm, cx, cy, 48.0, if win { ctx.pal.gold } else { ctx.pal.mute }, 2.0);
        let initial = p.name.chars().next().unwrap_or('?').to_string();
        txt_c(&mut pm, &ctx, &initial, cx, cy + 14.0, 42.0, true, if win { ctx.pal.gold } else { ctx.pal.ink2 });
        txt_c(&mut pm, &ctx, &p.name, cx, cy + 82.0, 17.0, true, ctx.pal.ink);
        txt_c(&mut pm, &ctx, &format!("LC {}", fmt_vi(p.luc_chien)), cx, cy + 106.0, 13.0, false, ctx.pal.ink2);
        if win {
            txt_c(&mut pm, &ctx, "★ THẮNG ★", cx, cy + 128.0, 13.0, true, ctx.pal.gold);
        }
    }
    txt_c(&mut pm, &ctx, "VS", MARGIN + CW / 2.0, cy + 14.0, 34.0, true, ctx.pal.red);
    y += 230.0;
    // Tỉ lệ lực chiến
    let total = (p1.luc_chien + p2.luc_chien).max(1) as f32;
    let f1 = p1.luc_chien as f32 / total;
    panel(&mut pm, MARGIN, y, CW, 96.0);
    txt(&mut pm, &ctx, &p1.name, MARGIN + 18.0, y + 34.0, 14.0, true, ctx.pal.ink);
    txt_r(&mut pm, &ctx, &p2.name, MARGIN + CW - 18.0, y + 34.0, 14.0, true, ctx.pal.ink);
    fill_round_rect(&mut pm, MARGIN + 18.0, y + 48.0, CW - 36.0, 14.0, 7.0, Rgba(255, 255, 255, 0.10));
    fill_round_rect(&mut pm, MARGIN + 18.0, y + 48.0, (CW - 36.0) * f1, 14.0, 7.0, ctx.pal.accent);
    txt_c(
        &mut pm,
        &ctx,
        &format!("{}% — {}%", (f1 * 100.0) as u32, ((1.0 - f1) * 100.0) as u32),
        MARGIN + CW / 2.0,
        y + 78.0,
        12.0,
        false,
        ctx.pal.mute,
    );
    y += 116.0;
    panel(&mut pm, MARGIN, y, CW, 80.0);
    txt_c(
        &mut pm,
        &ctx,
        &format!("Kết quả: {} thắng sau {} hiệp — {}", if winner == 1 { &p1.name } else { &p2.name }, rounds, reward),
        MARGIN + CW / 2.0,
        y + 48.0,
        14.0,
        true,
        ctx.pal.gold,
    );
    footer(&mut pm, &ctx, h, "/tt pk");
    png(&pm)
}

// ---------------------------------------------------------------------------
// (v) Thông báo boss xuất hiện · (w) Thông báo đại chiến tông môn
// ---------------------------------------------------------------------------

pub fn render_boss_spawn(b: &Boss) -> Result<Vec<u8>, String> {
    let h = 880u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · THÔNG BÁO", "BOSS XUẤT HIỆN!", &b.name);
    panel(&mut pm, MARGIN, y, CW, 150.0);
    txt_c(&mut pm, &ctx, "!", MARGIN + CW / 2.0, y + 58.0, 44.0, true, ctx.pal.red);
    txt_c(&mut pm, &ctx, &b.name, MARGIN + CW / 2.0, y + 96.0, 28.0, true, ctx.pal.red);
    txt_c(&mut pm, &ctx, &b.location, MARGIN + CW / 2.0, y + 126.0, 14.0, false, ctx.pal.ink2);
    y += 170.0;
    panel(&mut pm, MARGIN, y, CW, 118.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "THƯỞNG");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &b.reward, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.gold);
        ly += 22.0;
    }
    txt_c(&mut pm, &ctx, &format!("{} — gõ /tt sanboss để tham chiến", b.time_left), MARGIN + CW / 2.0, y + 96.0, 13.0, false, ctx.pal.ink2);
    footer(&mut pm, &ctx, h, "/tt sanboss");
    png(&pm)
}

pub struct DaiChien {
    pub clan_a: String,
    pub clan_b: String,
    pub time: String,
    pub prize: String,
}

impl DaiChien {
    pub fn sample() -> Self {
        DaiChien {
            clan_a: "Thanh Vân Tông".to_string(),
            clan_b: "Hắc Long Hội".to_string(),
            time: "20h00 Chủ Nhật tuần này".to_string(),
            prize: "50.000 Linh Thạch · Cờ Đại Chiến · Danh hiệu Tông Môn Mạnh Nhất".to_string(),
        }
    }
}

pub fn render_daichien(d: &DaiChien) -> Result<Vec<u8>, String> {
    let h = 920u32;
    let (mut pm, ctx, mut y) = base(h, "TU TIÊN · THÔNG BÁO", "ĐẠI CHIẾN TÔNG MÔN", "Trận chiến quyết định bá chủ tiên giới");
    panel(&mut pm, MARGIN, y, CW, 150.0);
    txt_c(&mut pm, &ctx, &d.clan_a, MARGIN + 190.0, y + 62.0, 22.0, true, ctx.pal.accent);
    txt_c(&mut pm, &ctx, "VS", MARGIN + CW / 2.0, y + 66.0, 30.0, true, ctx.pal.red);
    txt_c(&mut pm, &ctx, &d.clan_b, MARGIN + CW - 190.0, y + 62.0, 22.0, true, ctx.pal.red);
    txt_c(&mut pm, &ctx, &d.time, MARGIN + CW / 2.0, y + 112.0, 15.0, false, ctx.pal.gold);
    y += 170.0;
    panel(&mut pm, MARGIN, y, CW, 128.0);
    section_title(&mut pm, &ctx, MARGIN + 18.0, y + 26.0, "PHẦN THƯỞNG");
    let lines = wrap_text_lines(&ctx.fonts, "JT", 14.0, &d.prize, CW - 36.0);
    let mut ly = y + 58.0;
    for ln in lines {
        txt(&mut pm, &ctx, &ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.gold);
        ly += 22.0;
    }
    txt_c(&mut pm, &ctx, "Tông chủ gõ /tt tm auto on để đăng ký tự động", MARGIN + CW / 2.0, y + 102.0, 13.0, false, ctx.pal.ink2);
    footer(&mut pm, &ctx, h, "/tt tm");
    png(&pm)
}

// ---------------------------------------------------------------------------
// Caption mẫu kèm thẻ (tag + JOHNTRAN) — caption KHÔNG nằm trong ảnh.
// Format bot: "@Tên\nJOHNTRAN\n<nội dung>" (mention thật qua API).
// ---------------------------------------------------------------------------

/// (file mẫu, caption mẫu với tên người gọi là "Wuang").
pub const CAPTIONS: &[(&str, &str)] = &[
    ("menu.png", "@Wuang\nJOHNTRAN\nBÍ TỊCH TU TIÊN — Phi Thăng Tiên Giới đã mở! Gõ /tt <lệnh> để bắt đầu tu luyện."),
    ("hoso.png", "@Wuang\nJOHNTRAN\nHồ sơ đạo hữu Wuang — Luyện Khí tầng 7, lực chiến 8.640."),
    ("linhcan.png", "@Wuang\nJOHNTRAN\nLinh căn của bạn: Hỏa Linh Căn (42%) — Hỏa sinh Thổ, khắc Kim."),
    ("daohieu.png", "@Wuang\nJOHNTRAN\nĐạo hiệu: Thanh Vân Đạo Nhân — mây xanh thẳng lên trời."),
    ("diemdanh.png", "@Wuang\nJOHNTRAN\nĐiểm danh ngày 12 liên tiếp! +800 Linh Thạch đã về túi."),
    ("bxh-lc.png", "@Wuang\nJOHNTRAN\nBảng xếp hạng Lực Chiến — Top 10 tiên giới."),
    ("bxh-lt.png", "@Wuang\nJOHNTRAN\nBảng xếp hạng Linh Thạch — Top 10 tiên giới."),
    ("bxh-vip.png", "@Wuang\nJOHNTRAN\nBảng xếp hạng VIP — Top 10 tiên giới."),
    ("vuotai.png", "@Wuang\nJOHNTRAN\nCHIẾN THẮNG! Đã qua Ải 12 — Rừng U Minh trong 5 hiệp. +1.200 EXP, +450 Linh Thạch."),
    ("tinhtoa.png", "@Wuang\nJOHNTRAN\nTĩnh tọa 4 giờ — nhận +960 EXP. Linh khí đang tụ lại..."),
    ("dokiep.png", "@Wuang\nJOHNTRAN\nĐỘ KIẾP THÀNH CÔNG! Luyện Khí tầng 9 → Trúc Cơ tầng 1. Thiên đạo đã công nhận!"),
    ("luyendan.png", "@Wuang\nJOHNTRAN\nLuyện đan thành công — đã nhận Tụ Linh Đan (Thượng phẩm)."),
    ("duckhi.png", "@Wuang\nJOHNTRAN\nĐúc khí thành công — đã nhận Thanh Vân Kiếm (Cực phẩm)."),
    ("cuonghoa.png", "@Wuang\nJOHNTRAN\nCường hóa thành công — Thanh Vân Kiếm +6 → +7."),
    ("pet.png", "@Wuang\nJOHNTRAN\nLinh thú Tiểu Hỏa Hồ — cấp 15, kỹ năng Hỏa Cầu Thuật."),
    ("phuban.png", "@Wuang\nJOHNTRAN\nPhụ bản U Minh Động — đang ở tầng 3/5. Quái thủ: U Minh Quỷ Vương."),
    ("thap.png", "@Wuang\nJOHNTRAN\nVạn Ma Tháp — đang ở tầng 27/100. Lên tiếp không?"),
    ("boss.png", "@Wuang\nJOHNTRAN\nBOSS Cửu Vĩ Thiên Hồ xuất hiện! HP còn 62% — còn 14 phút."),
    ("tongmon.png", "@Wuang\nJOHNTRAN\nTông môn Thanh Vân Tông — cấp 5, 32/50 thành viên."),
    ("congphap.png", "@Wuang\nJOHNTRAN\nCông pháp Thanh Vân Kiếm Quyết — tầng 4/9, hệ Phong."),
    ("tui.png", "@Wuang\nJOHNTRAN\nTúi đồ của bạn — 12 vật phẩm, đã dùng 24/40 ô."),
    ("shop.png", "@Wuang\nJOHNTRAN\nChợ đen hôm nay — 6 món, số dư 12.500 Linh Thạch."),
    ("pk.png", "@Wuang\nJOHNTRAN\nPK: Wuang thắng Tiểu Bạch sau 7 hiệp! +500 Linh Thạch."),
    ("boss-spawn.png", "@Wuang\nJOHNTRAN\nBOSS XUẤT HIỆN! Cửu Vĩ Thiên Hồ ở Hồ Tiên — gõ /tt sanboss để tham chiến!"),
    ("daichien.png", "@Wuang\nJOHNTRAN\nĐẠI CHIẾN TÔNG MÔN! Thanh Vân Tông VS Hắc Long Hội — 20h00 Chủ Nhật!"),
];

// ---------------------------------------------------------------------------
// Dispatch theo spec JSON của games::tutien_cmd (GĐ1).
// Spec: { "type": "tutien", "kind", "title", "subtitle", "gameOn",
//         "bossAuto", "daiChien", "data": {...}, "caption", "rows", "lines" }.
// "data" mang dữ liệu THẬT (số người chơi, hồ sơ, tỉ lệ Linh Căn theo
// nhóm, chuỗi điểm danh tuần này...); các kind GĐ4-5 (bxh, cp, tui,
// shop, pk...) chưa có spec nên chưa nối dây — renderer của chúng đã
// sẵn trong module. GĐ3 đã nối: luyen/duc/ch, pet, pb/thap, boss, tm.
// ---------------------------------------------------------------------------

fn data_str(data: &serde_json::Value, k: &str) -> String {
    data.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn data_bool(data: &serde_json::Value, k: &str) -> bool {
    data.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn data_u(data: &serde_json::Value, k: &str) -> u64 {
    data.get(k).and_then(|v| v.as_u64()).unwrap_or(0)
}

fn data_i(data: &serde_json::Value, k: &str) -> i64 {
    data.get(k).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Render 1 thẻ Tu Tiên từ spec JSON. Kind lạ → về menu (không lỗi lệnh).
pub fn render_tutien_spec(spec: &serde_json::Value) -> Result<Vec<u8>, String> {
    let kind = spec.get("kind").and_then(|v| v.as_str()).unwrap_or("menu");
    let data = spec.get("data").cloned().unwrap_or(serde_json::Value::Null);
    let lines: Vec<String> = spec
        .get("lines")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    match kind {
        "menu" => render_menu(&MenuStatus {
            game_on: spec.get("gameOn").and_then(|v| v.as_bool()).unwrap_or(false),
            boss_auto: spec.get("bossAuto").and_then(|v| v.as_bool()).unwrap_or(false),
            daichien_auto: spec.get("daiChien").and_then(|v| v.as_bool()).unwrap_or(false),
            players: data_u(&data, "players") as u32,
        }),
        "hoso" => {
            // Spec GĐ4 có 3 field weapon/sect/partner → thẻ dài có panel
            // thêm; spec cũ không có → layout cũ 1020 (test render.rs).
            let show_extra = !data_str(&data, "weapon").is_empty()
                || !data_str(&data, "sect").is_empty()
                || !data_str(&data, "partner").is_empty();
            render_hoso_styled(
                &Player {
                    name: data_str(&data, "name"),
                    realm: data_str(&data, "realm"),
                    realm_tier: data_u(&data, "tier") as u32,
                    exp: data_u(&data, "exp"),
                    exp_max: data_u(&data, "exp_max"),
                    linh_can: data_str(&data, "linh_can"),
                    dao_hieu: data_str(&data, "dao_hieu"),
                    linh_thach: data_i(&data, "linh_thach").max(0) as u64,
                    luc_chien: data_i(&data, "luc_chien").max(0) as u64,
                    vip: data_u(&data, "vip") as u32,
                    weapon: data_str(&data, "weapon"),
                    sect: data_str(&data, "sect"),
                    partner: data_str(&data, "partner"),
                },
                show_extra,
                crate::menu_style::flat_enabled(spec),
            )
        }
        "linhcan" => {
            // [(tên, %, màu hex)] cố định thứ tự Ngũ Hành; % lấy từ spec.
            let mut elements: [(&'static str, u32, &'static str); 5] = [
                ("Kim", 0, "#e8e8e8"),
                ("Mộc", 0, "#54d6a0"),
                ("Thủy", 0, "#62dcff"),
                ("Hỏa", 0, "#ff7188"),
                ("Thổ", 0, "#f3c46b"),
            ];
            if let Some(arr) = data.get("elements").and_then(|v| v.as_array()) {
                for e in arr {
                    let name = e.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    let pct = e.get("pct").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    if let Some(i) = elements.iter().position(|(n, _, _)| *n == name) {
                        elements[i].1 = pct;
                    }
                }
            }
            render_linhcan(&LinhCan {
                main: data_str(&data, "main"),
                elements,
                sinh: data_str(&data, "sinh"),
                khac: data_str(&data, "khac"),
            })
        }
        "daohieu" => render_daohieu(&DaoHieu {
            name: data_str(&data, "name"),
            meaning: data_str(&data, "meaning"),
            bonus: data_str(&data, "bonus"),
        }),
        "diemdanh" => {
            let mut week = [false; 7];
            if let Some(arr) = data.get("week").and_then(|v| v.as_array()) {
                for (i, v) in arr.iter().enumerate().take(7) {
                    week[i] = v.as_bool().unwrap_or(false);
                }
            }
            render_diemdanh(&DiemDanh {
                streak: data_u(&data, "streak") as u32,
                today_reward: data_i(&data, "today_reward").max(0) as u64,
                week,
                claimed_today: data_bool(&data, "claimed_today"),
            })
        }
        "hd" => render_lines_card(
            1020,
            "TU TIÊN · CẨM NANG",
            "CẨM NANG TU TIÊN",
            "Phi Thăng Tiên Giới • A–Z",
            &lines,
            "/tt hd",
        ),
        // GĐ2: vượt ải / quét nhanh (chung 1 khung kết quả), tĩnh tọa, độ kiếp.
        "va" | "van" => render_vuotai(&VuotAi {
            zone: data_str(&data, "zone"),
            monster: data_str(&data, "monster"),
            monster_power: data_u(&data, "monster_power"),
            reward_exp: data_u(&data, "reward_exp"),
            reward_lt: data_u(&data, "reward_lt"),
            win: data_bool(&data, "win"),
            rounds: data_u(&data, "rounds") as u32,
        }),
        "tinhtoa" => render_tinhtoa(&TinhToa {
            hours: data_u(&data, "hours") as u32,
            exp_gained: data_u(&data, "exp_gained"),
            rate_per_hour: data_u(&data, "rate_per_hour"),
        }),
        "dk" => render_dokiep(&DoKiep {
            old_realm: data_str(&data, "old_realm"),
            new_realm: data_str(&data, "new_realm"),
            success: data_bool(&data, "success"),
            strikes: data_u(&data, "strikes") as u32,
        }),
        // GĐ3: luyện đan / đúc khí / cường hóa (chung 1 khung "lò / rèn").
        "luyen" | "duc" | "ch" => {
            let (kind, cmd): (&'static str, &'static str) = match kind {
                "duc" => ("Đúc Khí", "/tt duc"),
                "ch" => ("Cường Hóa", "/tt ch"),
                _ => ("Luyện Đan", "/tt luyen"),
            };
            render_chetao(&CheTao {
                kind,
                item: data_str(&data, "item"),
                from: data_str(&data, "from"),
                to: data_str(&data, "to"),
                materials: data_str(&data, "materials"),
                success_rate: data_u(&data, "success_rate") as u32,
                success: data_bool(&data, "success"),
                cmd,
            })
        }
        // GĐ3: linh thú.
        "pet" => render_pet(&Pet {
            name: data_str(&data, "name"),
            kind: data_str(&data, "kind"),
            level: data_u(&data, "level") as u32,
            element: data_str(&data, "element"),
            skill: data_str(&data, "skill"),
            power: data_u(&data, "power"),
        }),
        // GĐ3: phụ bản / Vạn Ma Tháp (chung 1 khung "cửa ải").
        "pb" | "thap" => {
            let (kind, cmd): (&'static str, &'static str) = match kind {
                "thap" => ("Vạn Ma Tháp", "/tt thap"),
                _ => ("Phụ Bản", "/tt pb"),
            };
            render_cuaai(&CuaAi {
                kind,
                name: data_str(&data, "name"),
                floor: data_u(&data, "floor") as u32,
                max_floor: data_u(&data, "max_floor") as u32,
                monster: data_str(&data, "monster"),
                reward: data_str(&data, "reward"),
                cmd,
            })
        }
        // GĐ3: săn boss.
        "boss" => render_boss(&Boss {
            name: data_str(&data, "name"),
            hp_pct: data
                .get("hp_pct")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            reward: data_str(&data, "reward"),
            time_left: data_str(&data, "time_left"),
            location: data_str(&data, "location"),
        }),
        // GĐ3: tông môn.
        "tm" => render_tongmon(&TongMon {
            name: data_str(&data, "name"),
            level: data_u(&data, "level") as u32,
            members: data_u(&data, "members") as u32,
            max_members: data_u(&data, "max_members") as u32,
            contribution: data_u(&data, "contribution"),
            leader: data_str(&data, "leader"),
        }),
        // GĐ5: boss tự động xuất hiện / đại chiến tông môn (renderer đã
        // có từ GĐ3, giờ mới nối dây theo spec của games::tutien_cmd).
        "boss_spawn" => render_boss_spawn(&Boss {
            name: data_str(&data, "name"),
            hp_pct: data
                .get("hp_pct")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32,
            reward: data_str(&data, "reward"),
            time_left: data_str(&data, "time_left"),
            location: data_str(&data, "location"),
        }),
        "daichien" => render_daichien(&DaiChien {
            clan_a: data_str(&data, "clan_a"),
            clan_b: data_str(&data, "clan_b"),
            time: data_str(&data, "time"),
            prize: data_str(&data, "prize"),
        }),
        // GĐ4: túi đồ / cửa hàng / chợ đen / PK / BXH.
        "tui" => {
            let items: Vec<Item> = data
                .get("items")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|e| Item {
                            name: e.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            qty: e.get("qty").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            tag: e.get("tag").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            rarity: e.get("rarity").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            render_tui(&items, data_u(&data, "used") as u32, data_u(&data, "cap") as u32)
        }
        "shop" | "choden" => {
            let items: Vec<ShopItem> = data
                .get("items")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|e| ShopItem {
                            name: e.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            price: e.get("price").and_then(|x| x.as_u64()).unwrap_or(0),
                            desc: e.get("desc").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            tag: e.get("tag").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let balance = data_i(&data, "balance").max(0) as u64;
            if kind == "choden" {
                render_shop(&items, balance, "CHỢ ĐEN", "Gõ /tt choden mua <mã> để mua — hàng hiếm đổi mỗi ngày")
            } else {
                render_shop(&items, balance, "CỬA HÀNG", "Gõ /tt shop mua <mã> [số lượng] để mua")
            }
        }
        "pk" => {
            let p1 = data.get("p1").cloned().unwrap_or(serde_json::Value::Null);
            let p2 = data.get("p2").cloned().unwrap_or(serde_json::Value::Null);
            let mk = |d: &serde_json::Value| Player {
                name: data_str(d, "name"),
                realm: String::new(),
                realm_tier: 0,
                exp: 0,
                exp_max: 1,
                linh_can: String::new(),
                dao_hieu: String::new(),
                linh_thach: 0,
                luc_chien: data_i(d, "luc_chien").max(0) as u64,
                vip: 0,
                weapon: String::new(),
                sect: String::new(),
                partner: String::new(),
            };
            render_pk(
                &mk(&p1),
                &mk(&p2),
                data_u(&data, "winner") as u8,
                data_u(&data, "rounds") as u32,
                &data_str(&data, "reward"),
            )
        }
        "bxh" => {
            let bkind = match data_str(&data, "kind").as_str() {
                "lt" => BxhKind::LinhThach,
                "vip" => BxhKind::Vip,
                _ => BxhKind::LucChien,
            };
            let entries: Vec<RankEntry> = data
                .get("entries")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|e| RankEntry {
                            rank: e.get("rank").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            name: e.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                            value: e.get("value").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            render_bxh(bkind, &entries, data_u(&data, "me_rank") as u32)
        }
        "notice" => render_lines_card(
            760,
            "TU TIÊN · THÔNG BÁO",
            spec.get("title").and_then(|v| v.as_str()).unwrap_or("THÔNG BÁO"),
            "Phi Thăng Tiên Giới",
            &lines,
            "/tt",
        ),
        _ => render_menu(&MenuStatus {
            game_on: spec.get("gameOn").and_then(|v| v.as_bool()).unwrap_or(false),
            boss_auto: false,
            daichien_auto: false,
            players: data_u(&data, "players") as u32,
        }),
    }
}

/// Thẻ danh sách dòng chữ (cẩm nang / thông báo) theo cùng khung design:
/// banner + tiêu đề + 1 panel chứa các dòng đã wrap + footer.
fn render_lines_card(
    h: u32,
    kick: &str,
    title: &str,
    sub: &str,
    lines: &[String],
    foot: &str,
) -> Result<Vec<u8>, String> {
    let (mut pm, ctx, y) = base(h, kick, title, sub);
    let mut wrapped: Vec<String> = Vec::new();
    for ln in lines {
        let mut ws = wrap_text_lines(&ctx.fonts, "JT", 14.0, ln, CW - 36.0);
        if ws.is_empty() {
            ws.push(String::new());
        }
        wrapped.append(&mut ws);
    }
    let avail = (h as f32 - y - 90.0).max(90.0);
    let ph = ((wrapped.len() as f32 * 22.0) + 52.0).min(avail);
    panel(&mut pm, MARGIN, y, CW, ph);
    let mut ly = y + 32.0;
    for ln in &wrapped {
        if ly > y + ph - 16.0 {
            break;
        }
        txt(&mut pm, &ctx, ln, MARGIN + 18.0, ly, 14.0, false, ctx.pal.ink);
        ly += 22.0;
    }
    footer(&mut pm, &ctx, h, foot);
    png(&pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn spec(kind: &str, data: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "type": "tutien",
            "kind": kind,
            "title": "TEST",
            "subtitle": "Phi Thăng Tiên Giới",
            "gameOn": true,
            "bossAuto": false,
            "daiChien": false,
            "rows": [],
            "lines": [],
            "data": data,
            "caption": "test",
        })
    }

    fn renders(kind: &str, data: serde_json::Value) {
        let png = render_tutien_spec(&spec(kind, data)).expect(kind);
        // PNG thật, đủ lớn (không phải thẻ rỗng).
        assert!(png.len() > 10_000, "{kind}: png qua nho {}", png.len());
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn gd5_boss_spawn_daichien_du_kho() {
        renders(
            "boss_spawn",
            serde_json::json!({
                "name": "Cửu Vĩ Thiên Hồ",
                "hp_pct": 1.0,
                "reward": "Kết liễu +300 EXP · +500 Linh Thạch.",
                "time_left": "Boss tự động · 6 giờ/lần",
                "location": "Tiên giới",
            }),
        );
        renders(
            "daichien",
            serde_json::json!({
                "clan_a": "Thanh Vân Tông",
                "clan_b": "Hắc Long Hội",
                "time": "20h00 Chủ Nhật",
                "prize": "Thanh Vân Tông thắng 1000 — 500 · Thắng +200 EXP +300 LT",
            }),
        );
    }

    #[test]
    fn gd4_tui_shop_choden_pk_bxh_hoso_du_kho() {
        renders(
            "tui",
            serde_json::json!({
                "items": [
                    {"name": "Kiếm Sắt ★ đang mặc", "qty": 1, "tag": "Kiếm", "rarity": "Thượng phẩm"},
                    {"name": "Tụ Khí Đan", "qty": 3, "tag": "Đan", "rarity": "Thượng phẩm"},
                    {"name": "Kiếm Gỗ", "qty": 2, "tag": "Kiếm", "rarity": "Thường"},
                ],
                "used": 3,
                "cap": 24,
            }),
        );
        renders(
            "shop",
            serde_json::json!({
                "items": [
                    {"name": "Kiếm Sắt", "price": 500, "desc": "Vũ khí cấp 3 · +45 lực chiến", "tag": "Kiếm"},
                    {"name": "Tụ Khí Đan", "price": 60, "desc": "Ăn bằng /tt an · +EXP theo cấp", "tag": "Đan"},
                ],
                "balance": 9500,
            }),
        );
        renders(
            "choden",
            serde_json::json!({
                "items": [
                    {"name": "Kiếm Ma", "price": 15000, "desc": "Vũ khí cấp 12 · +180 lực chiến", "tag": "Kiếm"},
                ],
                "balance": 20000,
                "date": "2026-11-30",
            }),
        );
        renders(
            "pk",
            serde_json::json!({
                "p1": {"name": "An", "luc_chien": 250},
                "p2": {"name": "Binh", "luc_chien": 100},
                "winner": 1,
                "rounds": 4,
                "reward": "thắng +100 EXP · +100 Linh Thạch",
            }),
        );
        renders(
            "bxh",
            serde_json::json!({
                "kind": "lc",
                "entries": [
                    {"rank": 1, "name": "An", "value": "800"},
                    {"rank": 2, "name": "Binh", "value": "500"},
                ],
                "me_rank": 1,
            }),
        );
        // BXH khi người gọi chưa có hạng (me_rank 0) cũng render được.
        renders(
            "bxh",
            serde_json::json!({
                "kind": "vip",
                "entries": [{"rank": 1, "name": "An", "value": "Cấp 15 · Luyện Khí tầng 9"}],
                "me_rank": 0,
            }),
        );
        // Hồ sơ có panel GĐ4 (vũ khí / tông / đạo lữ) → cao 1180.
        renders(
            "hoso",
            serde_json::json!({
                "name": "An",
                "realm": "Luyện Khí",
                "tier": 7,
                "exp": 100,
                "exp_max": 700,
                "linh_can": "Hỏa Linh Căn",
                "dao_hieu": "Liệt Hỏa Tiên",
                "linh_thach": 9500,
                "luc_chien": 250,
                "vip": 0,
                "weapon": "Kiếm Sắt",
                "sect": "Thanh Vân Tông",
                "partner": "Binh",
            }),
        );
        // Spec hoso cũ (không có 3 field GĐ4) giữ đúng kích thước cũ 750x1020.
        let old = render_tutien_spec(&spec(
            "hoso",
            serde_json::json!({
                "name": "Wuang",
                "realm": "Luyện Khí",
                "tier": 7,
                "exp": 1820,
                "exp_max": 2600,
                "linh_can": "Hỏa Linh Căn",
                "dao_hieu": "Liệt Hỏa Tiên",
                "linh_thach": 12500,
                "luc_chien": 8640,
                "vip": 0,
            }),
        ))
        .expect("hoso cu");
        assert_eq!(image::load_from_memory(&old).unwrap().dimensions(), (750, 1020));
        let full = render_tutien_spec(&spec(
            "hoso",
            serde_json::json!({
                "name": "An",
                "realm": "Luyện Khí",
                "tier": 7,
                "exp": 100,
                "exp_max": 700,
                "linh_can": "Hỏa Linh Căn",
                "dao_hieu": "Liệt Hỏa Tiên",
                "linh_thach": 9500,
                "luc_chien": 250,
                "vip": 0,
                "weapon": "Kiếm Sắt",
                "sect": "Thanh Vân Tông",
                "partner": "Binh",
            }),
        ))
        .expect("hoso gd4");
        assert_eq!(image::load_from_memory(&full).unwrap().dimensions(), (750, 1180));
    }
}
