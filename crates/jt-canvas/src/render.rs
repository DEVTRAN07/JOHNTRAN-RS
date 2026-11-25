// Port thiết kế Canvas MỚI (Aurora Cyber) từ core/canvas/*.js sang Rust.
// Nguồn JS đã đối chiếu:
//   brandTheme.js — bảng màu thương hiệu (accent #62dcff, nền #030914…).
//   theme.js      — hệ thiết kế chung (paintBackground, panel, button, text…).
//   menu.js       — lưới 10 thẻ danh mục + thẻ folder.
//   vip.js        — thẻ VIP (rows).
//   index.js      — thẻ card generic (sections).
//   music.js      — lưới tìm nhạc + đang phát.
//   welcome.js    — thẻ chào mừng / rời nhóm / cài đặt welcome.
//   settings.js   — gallery /theme (3 ảnh + random/next/reset).
//   status.js     — thẻ status (đã port trước, giữ nguyên hành vi).
//   themeBackgrounds.js — 3 ảnh nền Aurora Muse 01/02/03, chọn qua /theme.
// KHÔNG port core/canvas/menuPalette.js — code cũ chết, không file nào dùng
// (user xác nhận 2026-11-25): /theme chọn ẢNH NỀN, không chọn màu.
//
// Độ lệch so với JS (ghi rõ, không giấu):
//  - Font hệ thống (DejaVu/Arial qua Fonts::load) thay font JT của JS —
//    cùng cỡ/vị trí, khác nét chữ.
//  - tiny-skia không có shadow blur: panel/ribbon/khung không có bóng mờ;
//    chữ có bóng được xấp xỉ bằng bản sao tối lệch 1px (draw_text_shadowed).
//  - Không nén ngang chữ (scaleX): font thu nhỏ tới 9px rồi cắt "…" —
//    JS không bao giờ cắt chữ.
//  - Ảnh nền: chỉ dùng ảnh đã tải sẵn trong theme/ (JS tải khi cần qua
//    HTTP); thiếu ảnh → gradient Aurora fallback, không crash.
//  - Avatar: chỉ vẽ khi spec có đường dẫn file local; còn lại vẽ
//    monogram (initials) như JS fallback.
//  - Thumbnail nhạc: không tải HTTP; vẽ cover fallback; spec có
//    thumbnailPath local thì dùng.
//  - Màu chữ ngẫu nhiên: JS đổi màu theo renderSeed mỗi lần vẽ; Rust dùng
//    render_seed() theo thời gian nên cũng đổi mỗi lần vẽ (gallery theme).
//  - Status: CPU hiển thị load 1m (không phải %), DISK/UPLOAD/DOWNLOAD "N/A"
//    khi spec thiếu dữ liệu — như bản trước.
//  - Rộng render: WIDTH = 750 theo config.yml (canvas.width: 750). Ảnh mẫu
//    menu user gửi là 750x527 = đúng công thức JS round(750*900/1280).
//    Status đổi từ 1280x896 → 750x525 (cùng thiết kế, đúng config thật).

use crate::menu_icons::draw_category_icon;
use crate::theme::*;
use serde_json::Value;
use std::collections::HashMap;
use tiny_skia::*;

/// Vẽ 1 thẻ từ spec JSON. `kind` = loại thẻ (xem dispatch bên dưới).
pub fn dispatch(spec: &Value) -> Result<Pixmap, String> {
    let kind = spec
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("menu")
        .to_string();
    match kind.as_str() {
        // Menu: lưới 10 thẻ danh mục (menu.js renderMenuGrid).
        "menu" | "menu_grid" => Ok(render_menu_grid(spec)),
        // Thẻ folder: 1 danh mục (menu.js renderFolderCard).
        "menu-folder" | "menu_folder" => Ok(render_folder_card(spec)),
        // Thẻ VIP (vip.js renderVipCard).
        "vip" | "vip-card" | "vip_card" => Ok(render_vip_card(spec)),
        // Thẻ card generic (index.js renderCardToFile).
        "card" => Ok(render_card(spec)),
        // Nhạc (music.js).
        "music-grid" | "music_grid" | "search_grid" | "search" => Ok(render_search_grid(spec)),
        "music-nowplaying" | "music_nowplaying" | "now_playing" | "nowplaying" => {
            Ok(render_now_playing(spec))
        }
        // Chào mừng (welcome.js).
        "welcome" | "goodbye" | "welcome-card" | "welcome_card" => Ok(render_welcome_card(spec)),
        // Gallery /theme (settings.js renderThemeSettings).
        "theme" | "theme-settings" | "theme_settings" => Ok(render_theme_settings(spec)),
        // Status (status.js).
        "status" => Ok(render_status(spec)),
        other => Err(format!("unknown canvas type: {other}")),
    }
}

fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

fn get_i64(v: &Value, key: &str, default: i64) -> i64 {
    v.get(key).and_then(|x| x.as_i64()).unwrap_or(default)
}

fn get_f64(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(default)
}

fn get_arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

fn get_obj<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}

/// "12.3 GB" / "512 MB" — JS formatBytes.
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", bytes, UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Phần trăm dùng/tổng, làm tròn 1 chữ số thập phân.
fn percent(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64 * 1000.0).round() / 10.0
    }
}

/// "Linux 6.8.0 x64" — JS status.js os_display.
fn os_display(os: &str, kernel: &str, arch: &str) -> String {
    let os_name = match os {
        "linux" => "Linux",
        "darwin" => "macOS",
        "win32" | "windows" => "Windows",
        other => other,
    };
    let k = kernel.trim();
    let k = k.split(' ').next().unwrap_or(k);
    format!("{os_name} {k} {arch}")
}

fn clean_text(s: &str, fallback: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t.to_string()
    }
}

/// Initials: JS lấy chữ cái đầu của từ đầu + từ cuối.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.is_empty() {
        return "?".to_string();
    }
    let first = words[0].chars().next().unwrap_or('?');
    let last = words
        .last()
        .map(|w| w.chars().next().unwrap_or('?'))
        .unwrap_or('?');
    if words.len() == 1 {
        first.to_string().to_uppercase()
    } else {
        format!("{}{}", first, last).to_uppercase()
    }
}

/// Chuẩn hoá tên hiển thị: JS `normalizeMember` — chỉ giữ chữ + khoảng trắng.
fn normalize_member(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_whitespace())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "THÀNH VIÊN MỚI".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Vẽ avatar tròn: ảnh local nếu có, không thì monogram như JS fallback.
fn draw_avatar(pm: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, d: f32, name: &str, path: Option<&str>) {
    let mut drew = false;
    if let Some(p) = path {
        if let Ok(img) = load_local_image(p) {
            let r = d / 2.0;
            blend_image_clipped(
                pm,
                &img,
                Rect::from_xywh(cx - r, cy - r, d, d).unwrap(),
                Clip::Circle {
                    cx,
                    cy,
                    r,
                },
            );
            drew = true;
        }
    }
    if !drew {
        // Fallback JS: gradient + initials.
        let r = d / 2.0;
        let grad = gradient_circle(
            cx,
            cy,
            r,
            &["#102b4b", "#123b5b", "#241d50"],
            &[0.0, 0.55, 1.0],
        );
        fill_circle(pm, cx, cy, r, &grad);
        stroke_circle(
            pm,
            cx,
            cy,
            r - 1.0,
            &Rgba::from_hex("#62dcff", 0.55),
            1.5,
        );
        let ini = initials(name);
        draw_text_centered(
            pm,
            fonts,
            &ini,
            cx,
            cy + d * 0.16,
            d * 0.42,
            true,
            &Rgba::from_hex("#f4f9ff", 1.0),
        );
    }
}

/// Vẽ ảnh local vào pixmap (JPEG/PNG). None nếu đọc lỗi.
fn load_local_image(path: &str) -> Result<Pixmap, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut pm = Pixmap::new(w, h).ok_or("pixmap")?;
    for (i, px) in rgba.pixels().enumerate() {
        let x = (i as u32) % w;
        let y = (i as u32) / w;
        pm.paint_pixel(
            x as i32,
            y as i32,
            Color::from_rgba8(px[0], px[1], px[2], px[3]),
        );
    }
    Ok(pm)
}

// ---------------------------------------------------------------------------
// MENU — core/canvas/menu.js (renderMenuGrid / renderFolderCard)
// ---------------------------------------------------------------------------

/// Subtitle mặc định từng danh mục — JS MAIN_MENU_SUBTITLES.
fn menu_subtitle(slug: &str) -> &'static str {
    match slug {
        "info" => "Thông tin tài khoản",
        "public" => "Tiện ích dùng chung",
        "music" => "Nghe nhạc trực tuyến",
        "game" => "Trò chơi giải trí",
        "tools" => "Tự động hóa tác vụ",
        "test" => "Lệnh thử nghiệm",
        "anti" => "Bảo vệ nhóm",
        "manager" => "Quản lý thành viên",
        "admin" => "Quản trị bot",
        "mybot" => "Theo dõi bot",
        "hidden" => "Lệnh đặc biệt",
        _ => "",
    }
}

/// Alias slug → slug chuẩn của icon — JS FOLDER_ICON_ALIASES.
fn menu_icon_slug(slug: &str) -> &str {
    match slug {
        "utility" => "public",
        "group" => "manager",
        "bot" => "mybot",
        "special" => "hidden",
        _ => slug,
    }
}

/// Icon bot: vòng tròn + chữ "J" — JS drawBotIcon.
fn draw_bot_icon(pm: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, r: f32) {
    let grad = gradient_circle(cx, cy, r, &["#102b4b", "#123b5b", "#241d50"], &[0.0, 0.55, 1.0]);
    fill_circle(pm, cx, cy, r, &grad);
    stroke_circle(
        pm,
        cx,
        cy,
        r - s(1.0),
        &Rgba::from_hex("#62dcff", 0.65),
        s(1.2),
    );
    draw_text_centered(
        pm,
        fonts,
        "J",
        cx,
        cy + r * 0.32,
        r * 0.95,
        true,
        &Rgba::from_hex("#f4f9ff", 1.0),
    );
}

/// Đồng hồ HH:mm theo Asia/Ho_Chi_Minh — JS dùng Intl với timeZone đó.
fn hcm_clock() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // UTC+7, không DST.
    let hcm = secs + 7 * 3600;
    let h = (hcm / 3600) % 24;
    let m = (hcm / 60) % 60;
    format!("{h:02}:{m:02}")
}

/// Lưới 10 thẻ danh mục — JS renderMenuGrid.
/// Spec: { requesterName, requesterAvatarPath?, botVersion, prefix,
///         commands: [{ name, usage: "N lệnh", category: desc, slug }],
///         totalCommands }.
fn render_menu_grid(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let pal = aurora_palette();
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    let opts = BgOptions {
        veil_alpha: [0.025, 0.04, 0.055],
        vignette_alpha: 0.055,
        aurora_strength: 0.22,
        ..Default::default()
    };
    paint_aurora_background_opts(&mut pm, Some(&opts));

    let pad = s(24.0);
    let mut y = s(22.0);
    let accent = pal.accent();
    let text = pal.text();
    let muted = pal.muted();

    // Header: icon bot + JOHNTRAN-JS / DANH SÁCH TÍNH NĂNG; đồng hồ phải.
    let icon_r = s(22.0);
    draw_bot_icon(&mut pm, &fonts, pad + icon_r, y + icon_r, icon_r);
    draw_text_shadowed(
        &mut pm,
        &fonts,
        "JOHNTRAN-JS",
        pad + s(54.0),
        y + s(15.0),
        s(22.0),
        true,
        &text,
    );
    draw_text(
        &mut pm,
        &fonts,
        "DANH SÁCH TÍNH NĂNG",
        pad + s(54.0),
        y + s(34.0),
        s(10.5),
        false,
        &muted,
    );
    let clock = hcm_clock();
    let cw = measure_text(&fonts, &clock, s(13.0), false);
    draw_text(
        &mut pm,
        &fonts,
        &clock,
        (w as f32 - pad) - cw,
        y + s(20.0),
        s(13.0),
        false,
        &text,
    );
    y += s(58.0);

    // Dòng đếm: "N DANH MỤC" + "M LỆNH KHẢ DỤNG".
    let groups = get_arr(spec, "commands");
    let total: i64 = {
        let t = get_i64(spec, "totalCommands", -1);
        if t >= 0 {
            t
        } else {
            groups
                .iter()
                .map(|g| {
                    get_str(g, "usage")
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<i64>().ok())
                        .unwrap_or(0)
                })
                .sum()
        }
    };
    let counts = format!("{} DANH MỤC", groups.len());
    draw_text(
        &mut pm,
        &fonts,
        &counts,
        pad,
        y + s(7.0),
        s(10.0),
        true,
        &accent,
    );
    let avail = format!("{total} LỆNH KHẢ DỤNG");
    let aw = measure_text(&fonts, &avail, s(10.0), true);
    draw_text(
        &mut pm,
        &fonts,
        &avail,
        w as f32 - pad - aw,
        y + s(7.0),
        s(10.0),
        true,
        &muted,
    );
    y += s(26.0);

    // Lưới 3 cột.
    let cols = 3usize;
    let gap = s(12.0);
    let card_w = (w as f32 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let card_h = s(74.0);
    let mut row = 0usize;
    let mut col = 0usize;
    for g in groups {
        let x = pad + col as f32 * (card_w + gap);
        let gy = y + row as f32 * (card_h + gap);
        let slug = get_str(g, "slug").unwrap_or("info");
        let name = get_str(g, "name").unwrap_or("Info");
        let usage = get_str(g, "usage").unwrap_or("");
        let category = get_str(g, "category").unwrap_or_else(|| menu_subtitle(slug));
        let tile = Rgba::from_hex("#0c2038", 0.72);
        fill_rounded_rect(&mut pm, x, gy, card_w, card_h, s(10.0), &tile);
        stroke_rounded_rect(
            &mut pm,
            x,
            gy,
            card_w,
            card_h,
            s(10.0),
            &Rgba::from_hex("#62dcff", 0.20),
            s(1.0),
        );
        // Icon danh mục.
        draw_category_icon(&mut pm, menu_icon_slug(slug), x + s(28.0), gy + card_h / 2.0, s(40.0));
        // Tên + mô tả.
        let tx = x + s(54.0);
        draw_text(
            &mut pm,
            &fonts,
            &name.to_uppercase(),
            tx,
            gy + s(27.0),
            s(13.0),
            true,
            &text,
        );
        let sub = if category.is_empty() {
            menu_subtitle(slug).to_string()
        } else {
            category.to_string()
        };
        draw_text_max(
            &mut pm,
            &fonts,
            &sub,
            tx,
            gy + s(47.0),
            card_w - s(64.0),
            s(11.0),
            false,
            &muted,
        );
        // Pill số lệnh + chevron.
        let pill = usage.to_string();
        let pw = measure_text(&fonts, &pill, s(9.0), true) + s(12.0);
        let px = x + card_w - s(28.0) - pw;
        fill_rounded_rect(
            &mut pm,
            px,
            gy + s(14.0),
            pw,
            s(16.0),
            s(8.0),
            &Rgba::from_hex("#62dcff", 0.16),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &pill,
            px + pw / 2.0,
            gy + s(25.0),
            s(9.0),
            true,
            &accent,
        );
        draw_chevron(&mut pm, x + card_w - s(16.0), gy + card_h / 2.0, s(6.0), &muted);
        col += 1;
        if col >= cols {
            col = 0;
            row += 1;
        }
    }
    let rows = if groups.is_empty() {
        0
    } else {
        (groups.len() + cols - 1) / cols
    };
    y += rows as f32 * (card_h + gap);

    // Footer: thanh kính mờ — avatar + tên, số đếm, PREFIX, version.
    let fy = h as f32 - s(66.0);
    let footer = Rgba::from_hex("#0c2038", 0.78);
    fill_rounded_rect(&mut pm, pad, fy, w as f32 - 2.0 * pad, s(46.0), s(12.0), &footer);
    stroke_rounded_rect(
        &mut pm,
        pad,
        fy,
        w as f32 - 2.0 * pad,
        s(46.0),
        s(12.0),
        &Rgba::from_hex("#62dcff", 0.20),
        s(1.0),
    );
    let name = get_str(spec, "requesterName").unwrap_or("Người dùng");
    let avatar = get_str(spec, "requesterAvatarPath");
    draw_avatar(&mut pm, &fonts, pad + s(30.0), fy + s(23.0), s(32.0), name, avatar);
    // Chấm presence xanh.
    fill_circle(
        &mut pm,
        pad + s(44.0),
        fy + s(38.0),
        s(4.0),
        &Rgba::from_hex("#3ddc97", 1.0),
    );
    draw_text(
        &mut pm,
        &fonts,
        name,
        pad + s(56.0),
        fy + s(20.0),
        s(12.0),
        true,
        &text,
    );
    let counts = format!("{} DANH MỤC · {} LỆNH", groups.len(), total);
    draw_text(
        &mut pm,
        &fonts,
        &counts,
        pad + s(56.0),
        fy + s(36.0),
        s(9.0),
        false,
        &muted,
    );
    let prefix = get_str(spec, "prefix").unwrap_or("/");
    let version = get_str(spec, "botVersion").unwrap_or("v4.0.0");
    let right = format!("PREFIX {prefix} · {version}");
    let rw = measure_text(&fonts, &right, s(10.0), true);
    draw_text(
        &mut pm,
        &fonts,
        &right,
        w as f32 - pad - s(12.0) - rw,
        fy + s(28.0),
        s(10.0),
        true,
        &accent,
    );
    let _ = y;
    pm
}

/// Mũi tên chevron ">" — JS vẽ 2 đoạn thẳng.
fn draw_chevron(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: &Rgba) {
    let paint = solid_paint(color);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.5, cy - r);
    pb.line_to(cx + r * 0.5, cy);
    pb.line_to(cx - r * 0.5, cy + r);
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: s(1.6),
                line_cap: LineCap::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

/// Thẻ folder: 1 danh mục — JS renderFolderCard.
/// Spec: { title, subtitle, commands: [{name, usage}], footer? }.
fn render_folder_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let pal = aurora_palette();
    let w = WIDTH;
    let h = (w as f32 * 540.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background_opts(
        &mut pm,
        Some(&BgOptions {
            veil_alpha: [0.025, 0.04, 0.055],
            vignette_alpha: 0.055,
            aurora_strength: 0.22,
            ..Default::default()
        }),
    );
    let pad = s(24.0);
    let text = pal.text();
    let muted = pal.muted();
    let accent = pal.accent();
    let title = get_str(spec, "title").unwrap_or("DANH MỤC");
    let subtitle = get_str(spec, "subtitle").unwrap_or("");
    draw_text_shadowed(
        &mut pm,
        &fonts,
        &title.to_uppercase(),
        pad,
        s(48.0),
        s(22.0),
        true,
        &text,
    );
    if !subtitle.is_empty() {
        draw_text(&mut pm, &fonts, subtitle, pad, s(70.0), s(11.0), false, &muted);
    }
    let cmds = get_arr(spec, "commands");
    let mut y = s(96.0);
    let row_h = s(30.0);
    for c in cmds {
        let name = get_str(c, "name").unwrap_or("");
        let usage = get_str(c, "usage").unwrap_or("");
        fill_rounded_rect(
            &mut pm,
            pad,
            y,
            w as f32 - 2.0 * pad,
            row_h - s(6.0),
            s(8.0),
            &Rgba::from_hex("#0c2038", 0.66),
        );
        draw_text(&mut pm, &fonts, name, pad + s(12.0), y + s(16.0), s(12.0), true, &text);
        if !usage.is_empty() {
            let uw = measure_text(&fonts, usage, s(10.0), false);
            draw_text(
                &mut pm,
                &fonts,
                usage,
                w as f32 - pad - s(12.0) - uw,
                y + s(16.0),
                s(10.0),
                false,
                &muted,
            );
        }
        y += row_h;
        if y > h as f32 - s(50.0) {
            break;
        }
    }
    let footer = get_str(spec, "footer").unwrap_or("");
    if !footer.is_empty() {
        draw_text(
            &mut pm,
            &fonts,
            footer,
            pad,
            h as f32 - s(20.0),
            s(9.0),
            false,
            &accent,
        );
    }
    pm
}
