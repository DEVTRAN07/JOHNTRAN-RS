// Port thẻ hồ sơ thành viên (layout Kenne400k) từ
// core/canvas/profileCard.js — dùng cho lệnh /card (xem
// crates/commands/src/syscmds.rs: `card_spec` / `run_card`).
//
// Spec JSON (đúng shape `card_spec` đưa ra):
//   {
//     "type": "profile_card",
//     "name": "Quang Tran",            // thiếu → "Người dùng"
//     "avatarUrl": "https://...",       // chỉ dùng khi là đường dẫn local
//     "avatarPath": "assets/...",       // đường dẫn file local (ưu tiên)
//     "link": "@username" | "4186...",  // thiếu → "Tài khoản Zalo"
//     "rows": [["» Sinh nhật", "01/01"], ["» Giới tính", "Nam"], ...]
//   }
// `rows` tối đa 8 mục (JS slice(0, 8)), mỗi mục là [label, value] hoặc
// {label, value}; xếp lưới 2 cột như JS.
//
// Layout (JS, WIDTH = 750, S(px) = px):
//   pad 28, gap 11, cardGap 9, cardW (750-56-11)/2, cardH 72,
//   titleY 39, heroY 82, heroH 180, detailsY 296,
//   height = 296 + ceil(rows/2) * 81 + 53.
//   Hero: panel + avatar tròn 132 (ảnh local circle-crop, thiếu thì
//   gradient #1c6a85→#243454 + chữ cái đầu + vòng accent) + khối text.
//   Chi tiết: lưới thẻ 2 cột, mỗi thẻ label 8.5 mute + value 14 bold.
//   Footer: "JOHNTRAN  •  PROFILE" phải, mono 9 mute.
//
// Dispatch (worker Canvas nối vào render.rs — KHÔNG sửa file đó ở đây):
//   "profile_card" => crate::profile_card::render_profile_card(spec),
// Lưu ý: key là "profile_card" (đúng type mà card_spec emit), KHÔNG phải
// "card" — "card" hiện là thẻ generic (index.js renderCardToFile) vẫn
// được router/admin dùng cho thẻ thông báo, không được đổi.
//
// Độ lệch so với JS (ghi rõ, không giấu) — cùng quy ước các renderer khác:
//  - Font hệ thống (DejaVu/Arial qua Fonts::load) thay font JT của JS —
//    cùng cỡ/vị trí, khác nét chữ.
//  - Chữ JS tô màu ngẫu nhiên từng từ theo renderSeed; Rust vẽ màu đặc
//    đúng màu JS đã truyền (ink/ink2/mute/accent).
//  - Không nén ngang chữ: font thu nhỏ tới 9px rồi cắt "…" (draw_text_fit);
//    JS thu nhỏ tới 9px và không bao giờ cắt.
//  - Avatar: canvas không tải HTTP nên avatarUrl là URL Zalo luôn rơi
//    về monogram như fallback JS khi chưa có ảnh; chỉ vẽ ảnh thật khi
//    spec có đường dẫn file local (avatarPath, hoặc avatarUrl trông như
//    đường dẫn local — cùng quy ước renderer ghepchu trong render.rs).
//  - tiny-skia không có shadow blur nên panel không có bóng mờ như JS.

use crate::theme::*;
use serde_json::Value;
use tiny_skia::Pixmap;

const PAD: f32 = 28.0;
const GAP: f32 = 11.0;
const CARD_GAP: f32 = 9.0;
const CARD_H: f32 = 72.0;
const TITLE_Y: f32 = 39.0;
const HERO_Y: f32 = 82.0;
const HERO_H: f32 = 180.0;
const DETAILS_Y: f32 = 296.0;
const AVATAR_SIZE: f32 = 132.0;

fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

/// Một cặp [label, value] trong rows — JS chấp nhận mảng hoặc object.
fn row_pair(entry: &Value) -> (String, String) {
    if let Some(arr) = entry.as_array() {
        let label = arr
            .get(0)
            .and_then(|x| x.as_str())
            .filter(|t| !t.is_empty())
            .unwrap_or("THÔNG TIN");
        let value = arr
            .get(1)
            .and_then(|x| x.as_str())
            .unwrap_or("—");
        (label.to_string(), value.to_string())
    } else if entry.is_object() {
        let label = entry
            .get("label")
            .and_then(|x| x.as_str())
            .filter(|t| !t.is_empty())
            .unwrap_or("Thông tin");
        let value = entry
            .get("value")
            .and_then(|x| x.as_str())
            .unwrap_or("—");
        (label.to_string(), value.to_string())
    } else {
        ("THÔNG TIN".to_string(), "—".to_string())
    }
}

/// Đường dẫn avatar local nếu có — avatarPath ưu tiên; avatarUrl chỉ dùng
/// khi trông như đường dẫn local (không phải http), cùng quy ước renderer
/// ghepchu trong render.rs.
fn local_avatar_path(spec: &Value) -> Option<String> {
    if let Some(p) = get_str(spec, "avatarPath") {
        if !p.is_empty() {
            return Some(p.to_string());
        }
    }
    let u = get_str(spec, "avatarUrl")?;
    if u.starts_with("http") || u.is_empty() {
        return None;
    }
    if u.starts_with('/') || u.starts_with("assets/") || u.starts_with("theme/")
        || u.ends_with(".jpg")
        || u.ends_with(".jpeg")
        || u.ends_with(".png")
    {
        Some(u.to_string())
    } else {
        None
    }
}

/// Vẽ avatar tròn 132px tại (ax, ay): ảnh local circle-crop nếu đọc được,
/// không thì fallback JS — gradient chéo #1c6a85→#243454 + chữ cái đầu
/// (màu randomTextColor(name + ":profile-initial")) — rồi vòng accent
/// (r + 3, width 3) luôn vẽ đè lên trên như JS.
fn draw_profile_avatar(
    pm: &mut Pixmap,
    fonts: &Fonts,
    ax: f32,
    ay: f32,
    size: f32,
    raw_name: &str,
    path: Option<&str>,
) {
    let pal = aurora_palette();
    let cx = ax + size / 2.0;
    let cy = ay + size / 2.0;
    let r = size / 2.0;
    let mut drew_photo = false;
    if let Some(p) = path {
        if let Ok(img) = image::open(p) {
            let rgba = img.to_rgba8();
            let resized = image::imageops::resize(
                &rgba,
                size.max(1.0) as u32,
                size.max(1.0) as u32,
                image::imageops::FilterType::Triangle,
            );
            blend_image_clipped(
                pm,
                &resized,
                ax as i32,
                ay as i32,
                1.0,
                Clip::Circle { cx, cy, r },
            );
            drew_photo = true;
        }
    }
    if !drew_photo {
        // Gradient chéo như JS createLinearGradient(TL → BR).
        let mut tmp = new_pixmap(size.max(1.0) as u32, size.max(1.0) as u32);
        linear_gradient_rect(
            &mut tmp,
            0.0,
            0.0,
            size,
            size,
            0.0,
            0.0,
            0.0,
            size,
            size,
            &[
                (0.0, Rgba::from_hex("#1c6a85", 1.0)),
                (1.0, Rgba::from_hex("#243454", 1.0)),
            ],
        );
        if let Some(img) = image::RgbaImage::from_raw(
            size.max(1.0) as u32,
            size.max(1.0) as u32,
            tmp.data().to_vec(),
        ) {
            blend_image_clipped(
                pm,
                &img,
                ax as i32,
                ay as i32,
                1.0,
                Clip::Circle { cx, cy, r },
            );
        }
        let initial = raw_name
            .trim()
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        draw_text_middle(
            pm,
            fonts,
            "JT-Display-Bold",
            &initial,
            cx,
            cy,
            s(48.0),
            // Chữ cái đầu avatar đổi màu theo từng lần render (seed thời gian),
            // không cố định theo tên như trước.
            random_text_color(&render_seed().to_string()),
        );
    }
    // Vòng accent — JS vẽ sau cả hai nhánh.
    if let Some(path) = circle_path(cx, cy, r + s(3.0)) {
        stroke_path(pm, &path, pal.accent, s(3.0));
    }
}

/// Vẽ thẻ hồ sơ thành viên theo spec `profile_card`, trả Pixmap 750×H.
/// Không panic khi spec thiếu field — thiếu thì dùng fallback như JS
/// (tên "Người dùng", link "Tài khoản Zalo", rows rỗng, avatar monogram).
pub fn render_profile_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let raw_name = get_str(spec, "name").unwrap_or("");
    let name = if raw_name.is_empty() {
        "Người dùng".to_string()
    } else {
        raw_name.to_string()
    };
    let link_raw = get_str(spec, "link").unwrap_or("");
    let link = if link_raw.is_empty() {
        "Tài khoản Zalo".to_string()
    } else {
        format!("@{}", link_raw.trim_start_matches('@'))
    };
    let rows: Vec<(String, String)> = spec
        .get("rows")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().take(8).map(row_pair).collect())
        .unwrap_or_default();
    let row_count = rows.len().div_ceil(2);
    let card_w = (w as f32 - PAD * 2.0 - GAP) / 2.0;
    let height = DETAILS_Y + row_count as f32 * (CARD_H + CARD_GAP) + s(53.0);
    let h = (height as u32).max(1);
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    // Header.
    label(&mut pm, &fonts, "JOHNTRAN  /  MEMBER IDENTITY", PAD, TITLE_Y, s(10.0), tc.accent, "left");
    draw_text(
        &mut pm,
        &fonts,
        "JT-Display-Bold",
        "HỒ SƠ THÀNH VIÊN",
        PAD,
        TITLE_Y + s(37.0),
        s(28.0),
        pal.ink,
        "left",
    );

    // Hero panel.
    panel_aurora(&mut pm, PAD, HERO_Y, w as f32 - PAD * 2.0, HERO_H, s(18.0), None);
    let avatar_x = PAD + s(22.0);
    let avatar_y = HERO_Y + s(24.0);
    draw_profile_avatar(
        &mut pm,
        &fonts,
        avatar_x,
        avatar_y,
        s(AVATAR_SIZE),
        raw_name,
        local_avatar_path(spec).as_deref(),
    );
    let text_x = avatar_x + s(AVATAR_SIZE) + s(25.0);
    let text_w = w as f32 - text_x - PAD - s(22.0);
    label(&mut pm, &fonts, "ZALO ACCOUNT", text_x, HERO_Y + s(45.0), s(9.0), pal.mute, "left");
    draw_text_fit(
        &mut pm,
        &fonts,
        "JT-Display-Bold",
        &name,
        text_x,
        HERO_Y + s(84.0),
        s(28.0),
        pal.ink,
        "left",
        text_w,
    );
    draw_text_fit(
        &mut pm,
        &fonts,
        "JT-Mono",
        &link,
        text_x,
        HERO_Y + s(111.0),
        s(14.0),
        pal.ink2,
        "left",
        text_w,
    );
    // Huy hiệu "THÀNH VIÊN" — nền rgba(97,216,242,.13), chữ accent.
    fill_round_rect(
        &mut pm,
        text_x,
        HERO_Y + s(130.0),
        s(132.0),
        s(27.0),
        s(13.0),
        Rgba(97, 216, 242, 0.13),
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "THÀNH VIÊN",
        text_x + s(66.0),
        HERO_Y + s(148.0),
        s(8.5),
        tc.accent,
        "center",
    );
    draw_text_fit(
        &mut pm,
        &fonts,
        "JT",
        "Thông tin tài khoản Zalo",
        text_x,
        HERO_Y + s(166.0),
        s(10.0),
        pal.mute,
        "left",
        text_w,
    );

    // Lưới chi tiết 2 cột.
    label(
        &mut pm,
        &fonts,
        "THÔNG TIN CHI TIẾT",
        PAD,
        DETAILS_Y - s(13.0),
        s(10.0),
        tc.accent,
        "left",
    );
    for (index, (row_label, row_value)) in rows.iter().enumerate() {
        let col = (index % 2) as f32;
        let row = (index / 2) as f32;
        let x = PAD + col * (card_w + GAP);
        let y = DETAILS_Y + row * (CARD_H + CARD_GAP);
        panel_aurora(&mut pm, x, y, card_w, CARD_H, s(12.0), None);
        label(
            &mut pm,
            &fonts,
            row_label,
            x + s(14.0),
            y + s(25.0),
            s(8.5),
            pal.mute,
            "left",
        );
        draw_text_fit(
            &mut pm,
            &fonts,
            "JT-Bold",
            row_value,
            x + s(14.0),
            y + s(51.0),
            s(14.0),
            pal.ink,
            "left",
            card_w - s(28.0),
        );
    }

    // Footer.
    draw_text(
        &mut pm,
        &fonts,
        "JT-Mono",
        "JOHNTRAN  •  PROFILE",
        w as f32 - PAD,
        h as f32 - s(20.0),
        s(9.0),
        pal.mute,
        "right",
    );
    pm
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    use serde_json::json;

    fn png_size(pm: &Pixmap) -> (u32, u32) {
        let bytes = encode_png(pm).expect("encode png");
        let img = image::load_from_memory(&bytes).expect("decode png");
        img.dimensions()
    }

    fn full_spec() -> Value {
        json!({
            "type": "profile_card",
            "name": "Quang Tran",
            "avatarUrl": "https://example.com/avatar.jpg",
            "link": "@quangtran",
            "rows": [
                ["» Sinh nhật", "01/01/2000"],
                ["» Giới tính", "Nam"],
                ["» Bạn bè", "Có"],
                ["» Trạng thái", "Không có"],
                ["» UID", "418669971689260834"]
            ]
        })
    }

    #[test]
    fn profile_card_renders_750x592() {
        // 5 rows → 3 hàng lưới → 296 + 3*81 + 53 = 592.
        let pm = render_profile_card(&full_spec());
        assert_eq!(png_size(&pm), (750, 592));
    }

    #[test]
    fn profile_card_missing_fields_no_panic() {
        // 0 rows → 296 + 0 + 53 = 349; tên/link fallback, avatar monogram.
        let pm = render_profile_card(&json!({"type": "profile_card"}));
        assert_eq!(png_size(&pm), (750, 349));
    }

    #[test]
    fn profile_card_eight_rows() {
        // 8 rows → 4 hàng lưới → 296 + 4*81 + 53 = 673.
        let rows: Vec<Value> = (0..8)
            .map(|i| json!([format!("» Mục {i}"), format!("Giá trị {i}")]))
            .collect();
        let pm = render_profile_card(&json!({
            "type": "profile_card",
            "name": "Test",
            "rows": rows
        }));
        assert_eq!(png_size(&pm), (750, 673));
    }

    #[test]
    fn profile_card_bad_avatar_path_falls_back() {
        let mut spec = full_spec();
        spec["avatarPath"] = json!("/nonexistent/avatar.png");
        let pm = render_profile_card(&spec);
        assert_eq!(png_size(&pm), (750, 592));
    }

    #[test]
    fn profile_card_local_avatar_photo() {
        // Ảnh 16x16 thật trên đĩa → nhánh ảnh chạy, không fallback.
        let dir = std::env::temp_dir().join("jt-profile-card-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("avatar.png");
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([10, 120, 200, 255]));
        img.save(&path).expect("save test avatar");
        let mut spec = full_spec();
        spec["avatarPath"] = json!(path.to_string_lossy());
        let pm = render_profile_card(&spec);
        assert_eq!(png_size(&pm), (750, 592));
        let _ = std::fs::remove_file(&path);
    }
}
