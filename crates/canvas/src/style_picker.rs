//! Thẻ picker của lệnh /style — card Canvas liệt kê 7 mẫu menu + 2 mẫu tb
//! để chọn (user chốt 2026-11-27 ~16:40: "/style sẽ ra card ... mẫu đó vào
//! trong card").
//!
//! Mỗi ô xem trước là ẢNH MẪU THẬT render live bằng renderer Canvas thật
//! trong `render.rs` (menu: `render_menu_grid`/`render_menu_styled` theo
//! `"menuStyle"`; tb: `render_tb` theo `"tbStyle"`) — KHÔNG dùng ô
//! placeholder vẽ primitives, KHÔNG nhúng file PNG mẫu vào repo (push-files
//! chỉ nhận UTF-8, không đẩy được binary). Thumbnail live luôn khớp code
//! đang chạy trên main: mẫu nào đổi renderer thì picker tự đổi theo.
//!
//! Mapping mẫu (xem style-spec.md):
//! 1 = Aurora hiện tại (mặc định), 2 = Classic Modern Grid (demo 1),
//! 3 = Aurora Cyber HUD V2 (demo 2), 4 = Frosted Glass Welcome (demo 3),
//! 5 = Pastel Neumorphic (demo 4), 6 = Starry Night Cyber Glass (demo 5),
//! 7 = Aurora Flat (nâng cấp từ Aurora: nền phẳng + chữ cố định theo vai trò).
//! 2 mẫu tb: 1 = Thẻ RTF Hiện Đại, 2 = Minimalist Capsule 1 dòng (mặc định).
//! Thumbnail dùng chung renderer menu hiện tại để số liệu lấy từ registry
//! thay vì đóng đinh số lệnh cũ; tb dùng ví dụ đã chốt 21:47 (Anti-Link).

use serde_json::Value;
use tiny_skia::Pixmap;

use crate::render::{menu_pixmap, pixmap_to_rgba_image, tb_pixmap};
use crate::theme::{
    Clip, Fonts, Rgba, aurora_palette, blend_image_clipped, draw_text, draw_text_max,
    encode_jpeg, encode_png, fill_round_rect, new_pixmap, paint_aurora_background, render_seed,
    stroke_round_rect,
};

/// Kích thước thẻ picker (1280 rộng; cao 1566 để đủ chỗ cho thumbnail
/// thật 7 mẫu menu (3 hàng) + 2 mẫu tb — ô xem trước cao hơn bản placeholder cũ).
pub const PICKER_WIDTH: u32 = 1280;
pub const PICKER_HEIGHT: u32 = 2048;

/// Tên + mô tả ngắn của 1 mẫu menu (dùng chung cho thẻ picker và text
/// fallback khi render lỗi). `None` = số mẫu không hợp lệ.
pub fn menu_style_meta(id: u8) -> Option<(&'static str, &'static str)> {
    Some(match id {
        1 => ("Aurora Cyber", "Mẫu hiện tại · mặc định"),
        2 => ("Classic Modern Grid", "Lưới hiện đại · nền sáng"),
        3 => ("Aurora Cyber HUD V2", "HUD cyber · lưới neon"),
        4 => ("Frosted Glass Welcome", "Kính mờ · chào mừng"),
        5 => ("Pastel Neumorphic", "Pastel mềm · 10 mục"),
        6 => ("Starry Night Cyber Glass", "Đêm sao · kính cyber"),
        7 => ("Aurora Flat", "Nền phẳng · chữ cố định"),
        _ => return None,
    })
}

/// Tên + mô tả ngắn của 1 style NEXUS.
pub fn nexus_style_meta(id: u8) -> Option<(&'static str, &'static str)> {
    crate::menu_style::nexus_style_meta(id)
}

/// Clamp style NEXUS 1..=8.
pub fn clamp_nexus_style(v: u8) -> u8 {
    crate::menu_style::clamp_nexus_style(v)
}

/// Tên + mô tả ngắn của 1 mẫu tb./// Tên + mô tả ngắn của 1 mẫu tb.
pub fn tb_style_meta(id: u8) -> Option<(&'static str, &'static str)> {
    Some(match id {
        1 => ("Thẻ RTF Hiện Đại", "Thẻ nhiều tầng · hẹn thu hồi 8s"),
        2 => ("Minimalist Capsule", "1 dòng phẳng · siêu gọn"),
        _ => return None,
    })
}

/// Số mẫu menu hợp lệ (1..=7), sai → mặc định 1 (Aurora hiện tại).
pub fn clamp_menu_style(v: u8) -> u8 {
    if (1..=7).contains(&v) {
        v
    } else {
        1
    }
}

/// Số mẫu tb hợp lệ (1..=2), sai → mặc định 2 (Minimalist Capsule).
pub fn clamp_tb_style(v: u8) -> u8 {
    if (1..=2).contains(&v) {
        v
    } else {
        2
    }
}

fn spec_u8(spec: &Value, key: &str, default: u8) -> u8 {
    spec.get(key)
        .and_then(|v| v.as_u64())
        .map(|n| n as u8)
        .unwrap_or(default)
}

fn spec_str<'a>(spec: &'a Value, key: &str) -> &'a str {
    spec.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn hex(hex: &str, a: f32) -> Rgba {
    Rgba::from_hex(hex, a)
}

/// 10 nhóm thật của /menu (y hệt spec render mẫu menu-style-*.png và
/// `menu_groups()` trong router): INFO 2, UTILITY 8, MUSIC 2, GAME 5,
/// TOOLS 6 (có /checkapi), ANTI 24, GROUP 3, ADMIN 8, BOT 10, SPECIAL 8 = 76 lệnh
/// (77 lệnh registry trừ "menu" không thuộc nhóm nào — khớp
/// `collect_menu_groups` admin và test `menu_groups_du_75_lenh`).
/// /mybank thuộc Utility (public, role 0,
/// category "Tiện ích"); /tt thuộc Game (role 0, category "Game").
/// Canvas không phụ thuộc crate commands (tránh vòng tròn) nên bảng này
/// hardcode — thêm/bớt lệnh thì sửa cả registry lẫn bảng này (và
/// `menu_cmds_for` trong render.rs); test `menu_groups_json_khop_registry`
/// khóa các số dưới đây.
fn menu_groups_json() -> Value {
    serde_json::json!([
        {"name":"Info","usage":"2 lệnh","category":"Thông tin tài khoản & hướng dẫn","slug":"info"},
        {"name":"Utility","usage":"8 lệnh","category":"Tiện ích dùng chung cho mọi người","slug":"public"},
        {"name":"Music","usage":"2 lệnh","category":"Tìm kiếm và nghe nhạc","slug":"music"},
        {"name":"Game","usage":"5 lệnh","category":"Game và hoạt động giải trí","slug":"game"},
        {"name":"Tools","usage":"6 lệnh","category":"Công cụ tự động và xử lý tác vụ","slug":"tools"},
        {"name":"Anti","usage":"24 lệnh","category":"Bảo vệ nhóm và chống spam","slug":"anti"},
        {"name":"Group","usage":"3 lệnh","category":"Quản lý thành viên và tin nhắn","slug":"manager"},
        {"name":"Admin","usage":"8 lệnh","category":"Lệnh dành cho quản trị viên","slug":"admin"},
        {"name":"Bot","usage":"10 lệnh","category":"Theo dõi và điều khiển hoạt động bot","slug":"bot"},
        {"name":"Special","usage":"8 lệnh","category":"Các lệnh đặc biệt, không hiển thị công khai","slug":"hidden"}
    ])
}

/// Spec menu đầy đủ để render thumbnail live của mẫu `style_id`.
fn menu_thumb_spec(style_id: u8) -> Value {
    serde_json::json!({
        "type": "menu",
        "theme": "Aurora Cyber",
        "requesterName": "JOHNTRAN",
        "requesterAvatarPath": "",
        "botVersion": "1.0.0",
        "prefix": "/",
        "page": 1,
        "commands": menu_groups_json(),
        "totalCommands": 76,
        "menuStyle": style_id,
    })
}

/// Spec tb đầy đủ để render thumbnail live của mẫu `style_id` — nội dung
/// ví dụ đã chốt 21:47 (Anti-Link bật thành công).
fn tb_thumb_spec(style_id: u8) -> Value {
    if style_id == 1 {
        serde_json::json!({
            "type": "tb",
            "tbStyle": 1,
            "title": "THÔNG BÁO HỆ THỐNG",
            "text": "✓ Đã bật thành công chế độ Anti-Link cho nhóm!",
            "requesterName": "JOHNTRAN",
        })
    } else {
        serde_json::json!({
            "type": "tb",
            "tbStyle": 2,
            "title": "THÔNG BÁO HỆ THỐNG",
            "text": "[ ✅ THÀNH CÔNG ] Đã bật chế độ Anti-Link.",
            "requesterName": "JOHNTRAN",
        })
    }
}

/// Resize vừa khung (contain): giữ tỉ lệ ảnh gốc, thu nhỏ vừa w×h,
/// căn giữa trên nền trong suốt (phần thừa là nền ô picker, không cắt ảnh).
fn fit_image(img: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 {
        return image::RgbaImage::new(w.max(1), h.max(1));
    }
    let scale = (w as f32 / iw as f32).min(h as f32 / ih as f32);
    let nw = ((iw as f32 * scale).round() as u32).max(1);
    let nh = ((ih as f32 * scale).round() as u32).max(1);
    let resized = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
    let mut out = image::RgbaImage::new(w, h);
    let dx = (w - nw) / 2;
    let dy = (h - nh) / 2;
    image::imageops::overlay(&mut out, &resized, dx as i64, dy as i64);
    out
}

/// Blend 1 thumbnail thật vào ô xem trước (bo góc + viền mờ).
fn draw_thumb(pm: &mut Pixmap, img: &image::RgbaImage, x: f32, y: f32, w: f32, h: f32) {
    let fitted = fit_image(img, w as u32, h as u32);
    blend_image_clipped(
        pm,
        &fitted,
        x as i32,
        y as i32,
        1.0,
        Clip::RoundRect { x, y, w, h, r: 10.0 },
    );
    stroke_round_rect(pm, x, y, w, h, 10.0, hex("#1d3a55", 1.0), 1.0);
}

/// Badge "ĐANG DÙNG" góc phải trên của ô xem trước (nền accent đặc nên
/// đọc được trên mọi thumbnail).
fn draw_selected_badge(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, w: f32) {
    let pal = aurora_palette();
    let bw = 138.0;
    let bx = x + w - 12.0 - bw;
    fill_round_rect(pm, bx, y + 20.0, bw, 28.0, 14.0, pal.accent);
    draw_text(
        pm,
        fonts,
        "JT-Bold",
        "ĐANG DÙNG",
        bx + bw / 2.0,
        y + 40.0,
        15.0,
        hex("#04101f", 1.0),
        "center",
    );
}

/// Vẽ 1 ô mẫu menu trong picker: thumbnail thật + số + tên + mô tả + badge.
fn draw_menu_tile(
    pm: &mut Pixmap,
    fonts: &Fonts,
    id: u8,
    x: f32,
    y: f32,
    selected: bool,
) {
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = 384.0;
    let h = 330.0;
    fill_round_rect(pm, x, y, w, h, 16.0, hex("#0d2036", 0.92));
    if selected {
        stroke_round_rect(pm, x, y, w, h, 16.0, pal.accent, 3.0);
    } else {
        stroke_round_rect(pm, x, y, w, h, 16.0, hex("#1d3a55", 1.0), 1.5);
    }
    // Thumbnail thật: render live mẫu menu này (750x527) rồi fit vào ô.
    let thumb = pixmap_to_rgba_image(&menu_pixmap(&menu_thumb_spec(id)));
    draw_thumb(pm, &thumb, x + 12.0, y + 12.0, w - 24.0, 232.0);
    if selected {
        draw_selected_badge(pm, fonts, x, y, w);
    }
    let (name, desc) = menu_style_meta(id).unwrap_or(("?", "?"));
    draw_text_max(
        pm,
        fonts,
        "JT-Bold",
        &format!("{id} · {name}"),
        x + 16.0,
        y + 272.0,
        21.0,
        pal.ink,
        "left",
        Some(w - 32.0),
    );
    draw_text_max(
        pm,
        fonts,
        "JT-Regular",
        desc,
        x + 16.0,
        y + 300.0,
        15.0,
        pal.mute,
        "left",
        Some(w - 32.0),
    );
}

/// Vẽ 1 ô mẫu tb trong picker: thumbnail thật + số + tên + mô tả + badge.
fn draw_tb_tile(pm: &mut Pixmap, fonts: &Fonts, id: u8, x: f32, y: f32, selected: bool) {
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = 592.0;
    let h = 270.0;
    fill_round_rect(pm, x, y, w, h, 16.0, hex("#0d2036", 0.92));
    if selected {
        stroke_round_rect(pm, x, y, w, h, 16.0, pal.accent, 3.0);
    } else {
        stroke_round_rect(pm, x, y, w, h, 16.0, hex("#1d3a55", 1.0), 1.5);
    }
    // Thumbnail thật: render live mẫu tb này rồi fit vào ô.
    let thumb = pixmap_to_rgba_image(&tb_pixmap(&tb_thumb_spec(id)));
    draw_thumb(pm, &thumb, x + 12.0, y + 12.0, w - 24.0, 190.0);
    if selected {
        draw_selected_badge(pm, fonts, x, y, w);
    }
    let (name, desc) = tb_style_meta(id).unwrap_or(("?", "?"));
    draw_text(
        pm,
        fonts,
        "JT-Bold",
        &format!("{id} · {name}"),
        x + 16.0,
        y + 232.0,
        20.0,
        pal.ink,
        "left",
    );
    draw_text(
        pm,
        fonts,
        "JT-Regular",
        desc,
        x + 16.0,
        y + 258.0,
        14.0,
        pal.mute,
        "left",
    );
}

/// Vẽ thẻ picker /style từ spec JSON:
/// `{ "type": "style-picker", "menuStyle": 1-7, "tbStyle": 1-2,
///    "notice": "..." }` — số ngoài khoảng → về mặc định (1 / 2).
/// Vẽ một ô style NEXUS (màu accent, preview shell và trạng thái được chọn).
fn draw_nexus_tile(
    pm: &mut Pixmap,
    fonts: &Fonts,
    id: u8,
    x: f32,
    y: f32,
    selected: bool,
) {
    let (name, desc) = nexus_style_meta(id).unwrap_or(("?", "?"));
    let accent = hex(crate::menu_style::nexus_style_accent_hex(id), 1.0);
    let w = 592.0;
    let h = 82.0;
    fill_round_rect(pm, x, y, w, h, 14.0, hex("#0d2036", 0.96));
    stroke_round_rect(
        pm,
        x,
        y,
        w,
        h,
        14.0,
        if selected { accent } else { hex("#29445f", 1.0) },
        if selected { 2.5 } else { 1.0 },
    );
    fill_round_rect(pm, x + 12.0, y + 12.0, 5.0, h - 24.0, 2.5, accent);
    fill_round_rect(pm, x + 28.0, y + 14.0, 160.0, 18.0, 6.0, hex("#172c43", 1.0));
    fill_round_rect(pm, x + 28.0, y + 40.0, 235.0, 12.0, 6.0, hex("#172c43", 0.9));
    fill_round_rect(pm, x + 28.0, y + 58.0, 105.0, 10.0, 5.0, accent);
    draw_text(pm, fonts, "JT-Bold", &format!("{id:02} · {name}"), x + 285.0, y + 32.0, 19.0, hex("#f4f8ff", 1.0), "left");
    draw_text_max(pm, fonts, "JT-Regular", desc, x + 285.0, y + 57.0, 13.0, hex("#a9bfd8", 1.0), "left", Some(250.0));
    if selected {
        fill_round_rect(pm, x + w - 100.0, y + 8.0, 88.0, 20.0, 10.0, accent);
        draw_text(pm, fonts, "JT-Bold", "ĐANG DÙNG", x + w - 56.0, y + 22.0, 10.0, hex("#061321", 1.0), "center");
    }
}

pub fn render_style_picker(spec: &Value) -> Pixmap {pub fn render_style_picker(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = PICKER_WIDTH;
    let h = PICKER_HEIGHT;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    let menu_style = clamp_menu_style(spec_u8(spec, "menuStyle", 1));
    let tb_style = clamp_tb_style(spec_u8(spec, "tbStyle", 2));
    let nexus_style = clamp_nexus_style(spec_u8(spec, "nexusStyle", 1));
    let nexus_pack = spec_str(spec, "cardPack").eq_ignore_ascii_case("nexus");
    let notice = spec_str(spec, "notice");

    // Header.
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "JOHNTRAN · CHỌN STYLE",
        40.0,
        64.0,
        34.0,
        pal.ink,
        "left",
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Regular",
        "Bộ Classic giữ nguyên · NEXUS có 8 style · theme nền chọn độc lập",
        40.0,
        100.0,
        19.0,
        pal.mute,
        "left",
    );

    // Mục MENU: lưới 3 cột x 3 hàng (ô 384x330) — 7 mẫu.
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "MENU — 7 MẪU",
        40.0,
        150.0,
        22.0,
        pal.accent,
        "left",
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Regular",
        "/style menu [1-7 | random | next | reset]",
        1240.0,
        150.0,
        17.0,
        pal.mute,
        "right",
    );
    for (i, id) in (1u8..=7).enumerate() {
        let col = (i % 3) as f32;
        let row = (i / 3) as f32;
        draw_menu_tile(
            &mut pm,
            &fonts,
            id,
            40.0 + col * (384.0 + 24.0),
            170.0 + row * (330.0 + 20.0),
            id == menu_style,
        );
    }

    // Mục THÔNG BÁO: 2 ô cạnh nhau (ô 592x270) — dời xuống sau hàng
    // menu thứ 3 (hàng 3 kết thúc y=1200).
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "THÔNG BÁO — 2 MẪU",
        40.0,
        1230.0,
        22.0,
        pal.accent,
        "left",
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Regular",
        "/style tb [1 | 2]",
        1240.0,
        1230.0,
        17.0,
        pal.mute,
        "right",
    );
    for (i, id) in (1u8..=2).enumerate() {
        draw_tb_tile(
            &mut pm,
            &fonts,
            id,
            40.0 + i as f32 * (592.0 + 16.0),
            1250.0,
            id == tb_style,
        );
    }

    // NEXUS: tám preset mới, tách biệt hoàn toàn khỏi 7 mẫu menu Classic.
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "JOHNTRAN NEXUS — 8 STYLE",
        40.0,
        1542.0,
        22.0,
        hex("#62dcff", 1.0),
        "left",
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Regular",
        "/style pack nexus  ·  /style nexus [1-8 | random | next | reset]",
        1240.0,
        1542.0,
        15.0,
        pal.mute,
        "right",
    );
    for id in 1u8..=8 {
        let col = ((id - 1) % 2) as f32;
        let row = ((id - 1) / 2) as f32;
        draw_nexus_tile(
            &mut pm,
            &fonts,
            id,
            40.0 + col * 608.0,
            1560.0 + row * 88.0,
            nexus_pack && id == nexus_style,
        );
    }

    // Footer: notice (sau khi đổi xong) hoặc hướng dẫn ngắn.
    let footer = if notice.is_empty() {
        "Bộ Classic: /style pack classic · Bộ mới: /style pack nexus · /theme đổi nền riêng.".to_string()
    } else {
        notice.to_string()
    };
    draw_text_max(
        &mut pm,
        &fonts,
        "JT-Bold",
        &footer,
        640.0,
        2032.0,
        18.0,
        if notice.is_empty() { pal.mute } else { pal.green },
        "center",
        Some(1200.0),
    );
    pm
}

/// Vẽ thẻ picker rồi encode PNG — đường gọi từ canvas-render bin và
/// test (giữ nguyên cho đường PNG thẳng).
pub fn render_style_picker_png(spec: &Value) -> Result<Vec<u8>, String> {
    // Mục 6: đường /style gọi trực tiếp, không qua dispatch — chiếm
    // permit ở đây; thumbnail mẫu bên trong gọi dispatch thì acquire
    // lồng trên cùng thread được cho qua (xem render_semaphore).
    let _render_permit = crate::render_semaphore::acquire();
    let pm = render_style_picker(spec);
    encode_png(&pm)
}

/// Vẽ thẻ picker rồi encode JPEG q88 — đường gọi từ lệnh /style
/// (perf3 2026-11-30: picker 1280x1566 JPEG tổng encode+upload thắng
/// PNG Best ở cả 2 mức upload đã đo — 1886ms vs 4952ms @4.7ms/KB,
/// 4890ms vs 9752ms @13.3ms/KB; cùng q88 như mọi thẻ JPEG khác).
pub fn render_style_picker_jpeg(spec: &Value) -> Result<Vec<u8>, String> {
    // Mục 6: như render_style_picker_png (đường /style trực tiếp).
    let _render_permit = crate::render_semaphore::acquire();
    let pm = render_style_picker(spec);
    encode_jpeg(&pm, 88)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn meta_du_7_menu_2_tb() {
        for id in 1u8..=7 {
            assert!(menu_style_meta(id).is_some(), "thiếu meta menu {id}");
        }
        assert!(menu_style_meta(0).is_none());
        assert!(menu_style_meta(8).is_none());
        assert_eq!(menu_style_meta(1).unwrap().0, "Aurora Cyber");
        assert_eq!(menu_style_meta(5).unwrap().1, "Pastel mềm · 10 mục");
        assert_eq!(menu_style_meta(6).unwrap().0, "Starry Night Cyber Glass");
        assert_eq!(menu_style_meta(7).unwrap().0, "Aurora Flat");
        assert_eq!(menu_style_meta(7).unwrap().1, "Nền phẳng · chữ cố định");
        assert_eq!(tb_style_meta(1).unwrap().0, "Thẻ RTF Hiện Đại");
        assert_eq!(tb_style_meta(2).unwrap().0, "Minimalist Capsule");
        assert!(tb_style_meta(3).is_none());
    }

    #[test]
    fn menu_groups_json_khop_registry_76_lenh() {
        // Khóa số đếm theo registry thật (77 lệnh trừ "menu" = 76):
        // UTILITY 8 (có /mybank), GAME 5 (có /tt), TOOLS 6 (có /checkapi),
        // ADMIN 8, BOT 10 (có /style + /prefix + /setprefix), SPECIAL 8 — khớp
        // collect_menu_groups admin và menu_groups() trong router. Đổi
        // registry thì sửa cả bảng này.
        let groups = menu_groups_json();
        let arr = groups.as_array().expect("menu_groups_json phải là mảng");
        assert_eq!(arr.len(), 10, "menu phải có 10 nhóm");
        let count = |slug: &str| -> u64 {
            arr.iter()
                .find(|g| g.get("slug").and_then(|s| s.as_str()) == Some(slug))
                .and_then(|g| g.get("usage").and_then(|u| u.as_str()))
                .and_then(|u| u.split_whitespace().next())
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or_else(|| panic!("thiếu nhóm {slug}"))
        };
        assert_eq!(count("info"), 2);
        assert_eq!(count("public"), 8);
        assert_eq!(count("music"), 2);
        assert_eq!(count("game"), 5);
        assert_eq!(count("tools"), 6);
        assert_eq!(count("anti"), 24);
        assert_eq!(count("manager"), 3);
        assert_eq!(count("admin"), 8);
        assert_eq!(count("bot"), 10);
        assert_eq!(count("hidden"), 8);
        let total: u64 = arr
            .iter()
            .map(|g| {
                g.get("usage")
                    .and_then(|u| u.as_str())
                    .and_then(|u| u.split_whitespace().next())
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(total, 76);
        // totalCommands trong spec thumbnail phải bằng tổng các nhóm.
        let spec = menu_thumb_spec(1);
        assert_eq!(spec.get("totalCommands").and_then(|t| t.as_u64()), Some(76));
    }

    #[test]
    fn clamp_ve_mac_dinh_khi_sai() {
        assert_eq!(clamp_menu_style(3), 3);
        assert_eq!(clamp_menu_style(7), 7);
        assert_eq!(clamp_menu_style(0), 1);
        assert_eq!(clamp_menu_style(8), 1);
        assert_eq!(clamp_menu_style(9), 1);
        assert_eq!(clamp_tb_style(1), 1);
        assert_eq!(clamp_tb_style(0), 2);
        assert_eq!(clamp_tb_style(5), 2);
    }

    #[test]
    fn live_thumbs_render_du_7_menu_2_tb() {
        // Đường thumbnail live: mỗi mẫu menu + tb đều render được qua
        // dispatch (đúng renderer thật, không phải ảnh placeholder).
        for id in 1u8..=7 {
            let png = crate::render::dispatch(&menu_thumb_spec(id))
                .unwrap_or_else(|e| panic!("menu thumb {id} render lỗi: {e}"));
            assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
            assert!(png.len() > 10_000, "menu thumb {id} quá nhỏ: {}", png.len());
        }
        for id in 1u8..=2 {
            let png = crate::render::dispatch(&tb_thumb_spec(id))
                .unwrap_or_else(|e| panic!("tb thumb {id} render lỗi: {e}"));
            assert!(png.len() > 5_000, "tb thumb {id} quá nhỏ: {}", png.len());
        }
    }

    #[test]
    fn render_picker_ra_png_khong_loi() {
        let spec = json!({
            "type": "style-picker",
            "menuStyle": 3,
            "tbStyle": 1,
            "notice": "✅ Đã chọn Aurora Cyber HUD V2 làm mẫu menu.",
        });
        let png = render_style_picker_png(&spec).expect("picker phải render được PNG");
        // PNG signature + kích thước thật (không phải ảnh rỗng).
        assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert!(png.len() > 10_000, "PNG picker quá nhỏ: {}", png.len());
        let pm = render_style_picker(&spec);
        assert_eq!(pm.width(), PICKER_WIDTH);
        assert_eq!(pm.height(), PICKER_HEIGHT);
    }

    #[test]
    fn render_picker_mac_dinh_khi_spec_thieu() {
        let spec = json!({ "type": "style-picker" });
        let png = render_style_picker_png(&spec).expect("spec thiếu field vẫn render được");
        assert!(png.len() > 10_000);
        // Số ngoài khoảng → clamp về mặc định, vẫn render được.
        let spec = json!({ "type": "style-picker", "menuStyle": 99, "tbStyle": 7 });
        let png = render_style_picker_png(&spec).expect("số ngoài khoảng vẫn render được");
        assert!(png.len() > 10_000);
    }
}
