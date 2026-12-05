// Port thiết kế Canvas MỚI (Aurora Cyber) từ core/canvas/*.js sang Rust.
// Nguồn JS đã đối chiếu:
//   brandTheme.js — bảng màu thương hiệu (accent #62dcff, nền #030914…).
//   theme.js      — hệ thiết kế chung (paintBackground, panel, button, text…).
//   menu.js       — lưới 10 thẻ danh mục + thẻ folder.
//   vip.js        — thẻ VIP (rows).
//   index.js      — thẻ card generic (sections).
//   music.js      — lưới tìm nhạc + đang phát.
//   welcome.js    — thẻ chào mừng / rời nhóm / cài đặt welcome.
//   settings.js   — gallery /theme (6 ảnh + random/next/reset) + events +
//                   admin (renderEventSettings / renderAdminCard).
//   monitoring.js — stats + jobs (renderStatsCard / renderJobsCard).
//   topchat.js    — bảng xếp hạng chat (renderTopChat).
//   botGroups.js  — nhóm đang bật (renderBotGroups).
//   status.js     — thẻ status (đã port trước, giữ nguyên hành vi).
//   caro.js       — bàn cờ 16×16 (renderCaro).
//   sam.js / tlmn.js + playingCards.js — bàn + bài trên tay.
//   noituGuide.js — thẻ hướng dẫn Nối Từ (renderNoituGuide).
//   ghepchu.js    — thẻ Ghép Chữ (renderGhepChuCard).
//   media-card — thẻ ảnh/gif/meme/afk (lệnh mới gif/pin/meme/afk:
//                render_media_card + render_media_gif).
//   themeBackgrounds.js — 6 ảnh nền Aurora Muse 01–06, chọn qua /theme.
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
//  - Avatar: JS tải ảnh thật qua HTTP (avatarCache); Rust không tải HTTP
//    nên chỉ vẽ khi spec có đường dẫn file local, còn lại vẽ monogram
//    (initials) — monogram là fallback riêng của Rust, không phải của JS.
//  - Thumbnail nhạc: không tải HTTP; vẽ cover fallback; spec có
//    thumbnailPath local thì dùng.
//  - Màu chữ ngẫu nhiên: JS đổi màu theo renderSeed mỗi lần vẽ; Rust dùng
//    render_seed() theo thời gian nên cũng đổi mỗi lần vẽ (gallery theme).
//  - Status: CPU hiển thị load 1m (không phải %); RAM/DISK theo byte,
//    mạng theo KB/s, OS/kernel/arch từ status_spec (Linux + macOS đều
//    có số thật). "N/A"/"—" chỉ khi spec thiếu key (caller cũ).
//  - Rộng render: WIDTH = 750 theo config.yml (canvas.width: 750). Ảnh mẫu
//    menu user gửi là 750x527 = đúng công thức JS round(750*900/1280).
//    Status đổi từ 1280x896 → 750x525 (cùng thiết kế, đúng config thật).
//  - Stats/jobs: panel dùng panel_aurora (kính mờ Aurora) thay gradient
//    card riêng của monitoring.js; số liệu thiếu → "Chưa có dữ liệu" /
//    "Chưa đủ mẫu" / "N/A" đúng nhánh JS. Stats: spec Rust đưa {} khi
//    LatencyStat vắng (JS dùng null) nên kiểm tra "có p95Ms không" thay vì
//    "object có truthy không" — kết quả hiển thị như nhau.
//  - Events/admin: panel dùng panel_aurora; pill BẬT/TẮT vẽ bằng fill+stroke
//    (JS dùng ctx.fill/stroke trực tiếp, cùng màu).
//  - Bot-groups/topchat: avatar nhóm/thành viên/bot trong spec là URL Zalo,
//    canvas không tải HTTP nên luôn rơi về monogram (initials) như
//    fallback JS khi avatarCache chưa có ảnh; vòng tròn accent vẫn vẽ đủ.
//    Monogram bot-groups dùng 2 initials ("N1") thay vì 1 ký tự ("N") như
//    JS — cùng helper initials() với các thẻ khác.
//    Số tin nhắn định dạng vi-VN ("1.234") như JS toLocaleString.
//  - Topchat: JS dùng font JT-Mono cho số tin/budge; Rust dùng font hệ
//    thống (JT/JT-Bold) — cùng cỡ/vị trí, khác nét chữ.
//  - GAME (so với core/canvas/{caro,sam,tlmn,ghepchu,noituGuide}.js):
//    game dùng scale = WIDTH/1080 (px(v)=round(v*scale)), riêng ghepchu /
//    noituGuide dùng khổ cố định 1280 (scale 750/1280); avatar người chơi
//    không tải HTTP (JS tải qua canvasWorker cache) nên luôn vẽ monogram;
//    ảnh template ghepchu chỉ dùng file local `assets/games/ghepchu-template.jpg`
//    (không tải HTTP), thiếu thì vẽ template fallback; hình minh hoạ
//    noitu-guide (sách/não/cúp) và mascot ghepchu (chibi/robot) vẽ lại đơn
//    giản bằng vector (không pixel-identical với bản JS); emoji 🔥/🔒/● trong
//    sam/tlmn bị bỏ qua (font hệ thống không có glyph, fontdue bỏ ký tự
//    thiếu); sam/tlmn render bằng cùng 1 code chung (khác tiêu đề, màu phụ,
//    chuỗi hướng dẫn).
//  - Shape spec tối thiểu cho game (JS field, worker game phải emit đúng):
//    `caro` = {"session": {...caro_canvas_spec...}}; `sam`/`tlmn` =
//    {"view":"table"|"hand","room":{"id","bet","mode","players","turnUid",
//    "waiting","lastPlay","previousWinnerUid","playedCount","samStatus",
//    "practice"},"player":{"uid","name","ai","handCount","place"},
//    "hand":[{"suit","rank"}],"isTurn","isAdmin","notice"}; `noitu-guide`
//    = {} (tĩnh); `ghepchu` = {"status":"active"|"finished"|"stopped",
//    "remainingSeconds","score","streak","bestStreak","correct","skipped",
//    "playerName","requesterAvatarUrl","letters","clue","version","botName"}
//    (clue = chuỗi mẹo chơi, mặc định JS).
//  - Lưu ý: spec `sam`/`tlmn`/`noitu-guide`/`ghepchu` chưa có trong games
//    (chỉ `caro_canvas_spec()` đã có) — worker game cần emit đúng shape trên;
//    router cần map spec type → render_png (hiện chỉ caro có hàm spec trong games).

use crate::menu_icons::draw_category_icon;
use crate::theme::*;
use serde_json::Value;
use tiny_skia::*;

// --- Wrapper cục bộ cho gọn call-site (delegate sang crate::theme) ---
// theme.rs dùng family ("JT"/"JT-Bold") + align ("left"/"center"/"right");
// ở đây dùng dạng ngắn (text, x, y, size, bold, color) như bản JS.

fn fam(bold: bool) -> &'static str {
    if bold {
        "JT-Bold"
    } else {
        "JT"
    }
}

fn draw_text(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text(pm, fonts, fam(bold), text, x, y, size, *color, "left");
}

fn draw_text_max(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, max_w: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text_max(pm, fonts, fam(bold), text, x, y, size, *color, "left", Some(max_w));
}

fn draw_text_shadowed(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text_shadowed(pm, fonts, fam(bold), text, x, y, size, *color, "left", None);
}

fn draw_text_centered_shadowed(pm: &mut Pixmap, fonts: &Fonts, text: &str, cx: f32, y: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text_shadowed(pm, fonts, fam(bold), text, cx, y, size, *color, "center", None);
}

fn draw_text_centered(pm: &mut Pixmap, fonts: &Fonts, text: &str, cx: f32, baseline: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text(pm, fonts, fam(bold), text, cx, baseline, size, *color, "center");
}

fn draw_text_right(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text(pm, fonts, fam(bold), text, x, y, size, *color, "right");
}

fn draw_text_right_max(pm: &mut Pixmap, fonts: &Fonts, text: &str, x: f32, y: f32, max_w: f32, size: f32, bold: bool, color: &Rgba) {
    crate::theme::draw_text_max(pm, fonts, fam(bold), text, x, y, size, *color, "right", Some(max_w));
}

/// Đường kẻ ngang mờ (divider giữa các hàng) — JS `rgba(255,255,255,.07)`.
fn hline(pm: &mut Pixmap, x1: f32, x2: f32, y: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y);
    pb.line_to(x2, y);
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, Rgba(255, 255, 255, 0.07), s(1.0).max(1.0));
    }
}

/// "1.234.567" — JS Number.toLocaleString("vi-VN").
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

/// Port JS monitoring.js `percent`: n<=1 là tỉ lệ (x100), ngược lại là %
/// sẵn; làm tròn nguyên, không phải số → "0%".
fn mon_percent(v: Option<f64>) -> String {
    match v {
        Some(n) if n.is_finite() => {
            let p = if n <= 1.0 { n * 100.0 } else { n };
            format!("{}%", p.round() as i64)
        }
        _ => "0%".to_string(),
    }
}

/// Port JS monitoring.js `milliseconds`: n.toFixed(1) + " ms", thiếu → "N/A".
fn mon_ms(v: Option<f64>) -> String {
    match v {
        Some(n) if n.is_finite() => format!("{n:.1} ms"),
        _ => "N/A".to_string(),
    }
}

fn get_f64_opt(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|x| x.as_f64())
}

fn measure_text(fonts: &Fonts, text: &str, size: f32, bold: bool) -> f32 {
    crate::theme::measure_text(fonts, fam(bold), text, size)
}

// --- "Aurora Flat" (style 7, menu_style::MENU_STYLE_FLAT) -----------------
// Nâng cấp tại chỗ từ card Aurora (user chốt 2026-12-02 19:38, xem
// ~/workspace/jt-uxui-upgrade/DESIGN.md): nền/panel phẳng, viền hairline
// trắng 0.08, màu chữ CỐ ĐỊNH theo vai trò (không randomize_text), nhịp
// 2 font sans đậm + JetBrains Mono nhúng sẵn. Aurora cũ (style 1) giữ
// nguyên bên dưới — các helper này chỉ dùng trong nhánh Flat.
fn measure_text_mono(fonts: &Fonts, text: &str, size: f32, bold: bool) -> f32 {
    crate::theme::measure_text(
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        size,
    )
}

fn draw_text_mono(
    pm: &mut Pixmap,
    fonts: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) {
    crate::theme::draw_text(
        pm,
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        *color,
        "left",
    );
}

fn draw_text_mono_right(
    pm: &mut Pixmap,
    fonts: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) {
    crate::theme::draw_text(
        pm,
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        *color,
        "right",
    );
}

fn draw_text_mono_right_max(
    pm: &mut Pixmap,
    fonts: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) {
    crate::theme::draw_text_max(
        pm,
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        *color,
        "right",
        Some(max_w),
    );
}

fn draw_text_mono_max(
    pm: &mut Pixmap,
    fonts: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) {
    crate::theme::draw_text_max(
        pm,
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        *color,
        "left",
        Some(max_w),
    );
}

fn draw_text_mono_centered(
    pm: &mut Pixmap,
    fonts: &Fonts,
    text: &str,
    cx: f32,
    baseline: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) {
    crate::theme::draw_text(
        pm,
        fonts,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        cx,
        baseline,
        size,
        *color,
        "center",
    );
}

/// Nền phẳng Flat + khung 2 lớp TEMPLATE §1 — nay là
/// `paint_aurora_background` (đã port sang shell phẳng, xem theme.rs).
fn flat_bg(pm: &mut Pixmap, w: u32, h: u32) {
    crate::theme::paint_aurora_background(pm, w, h);
}

/// Panel phẳng Flat — thay `panel_aurora` (gradient + ray sáng dọc).
fn flat_panel(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32) {
    use crate::menu_style::FLAT_SURFACE;
    fill_rounded_rect(pm, x, y, w, h, r, &Rgba::from_hex(FLAT_SURFACE, 1.0));
    stroke_rounded_rect(pm, x, y, w, h, r, &crate::menu_style::flat_hairline(), s(1.0));
}

/// Icon bot "J": vòng tròn phẳng — gốc dùng gradient tròn
/// (`fill_circle_gradient`), nay phẳng #16273f + viền cyan 0.65.
fn flat_bot_icon(pm: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, r: f32) {
    use crate::menu_style::{FLAT_ACCENT, FLAT_INK, FLAT_SURFACE2};
    fill_circle(pm, cx, cy, r, &Rgba::from_hex(FLAT_SURFACE2, 1.0));
    stroke_circle(
        pm,
        cx,
        cy,
        r - s(1.0),
        &Rgba::from_hex(FLAT_ACCENT, 0.65),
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
        &Rgba::from_hex(FLAT_INK, 1.0),
    );
}

/// Avatar Flat: ảnh thật nếu có path (nội dung thật giữ nguyên), không có
/// thì monogram trên vòng tròn phẳng — thay fallback gradient của
/// `draw_avatar` (chỉ dùng trong nhánh Flat).
fn draw_avatar_flat(
    pm: &mut Pixmap,
    fonts: &Fonts,
    cx: f32,
    cy: f32,
    d: f32,
    name: &str,
    path: Option<&str>,
) {
    use crate::menu_style::{FLAT_ACCENT, FLAT_INK, FLAT_SURFACE2};
    let mut drew = false;
    if let Some(p) = path {
        if let Ok(img) = load_local_image(p) {
            let r = d / 2.0;
            let resized = image::imageops::resize(
                &img,
                d.max(1.0) as u32,
                d.max(1.0) as u32,
                image::imageops::FilterType::Triangle,
            );
            blend_image_clipped(
                pm,
                &resized,
                (cx - r) as i32,
                (cy - r) as i32,
                1.0,
                Clip::Circle { cx, cy, r },
            );
            drew = true;
        }
    }
    if !drew {
        let r = d / 2.0;
        fill_circle(pm, cx, cy, r, &Rgba::from_hex(FLAT_SURFACE2, 1.0));
        stroke_circle(
            pm,
            cx,
            cy,
            r - 1.0,
            &Rgba::from_hex(FLAT_ACCENT, 0.65),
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
            &Rgba::from_hex(FLAT_INK, 1.0),
        );
    }
}

fn wrap_text_lines(fonts: &Fonts, text: &str, size: f32, bold: bool, max_w: f32) -> Vec<String> {
    crate::theme::wrap_text_lines(fonts, fam(bold), size, text, max_w)
}

/// Chuỗi label đã UPPERCASE + hair-space — theme::label vẽ trực tiếp,
/// còn đây chỉ trả chuỗi để dùng trong draw_text.
fn label_spaced(text: &str) -> String {
    sanitize_glyphs(text)
        .to_uppercase()
        .chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{200a}")
}

fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: &Rgba) {
    if let Some(p) = circle_path(cx, cy, r) {
        fill_path(pm, &p, *color);
    }
}

fn stroke_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: &Rgba, width: f32) {
    if let Some(p) = circle_path(cx, cy, r) {
        stroke_path(pm, &p, *color, width);
    }
}

/// Tô tròn bằng gradient xuyên tâm (JS radial gradient). Giữ lại cho
/// tham chiếu; không còn gọi trên đường vẽ mới (TEMPLATE §10).
#[allow(dead_code)]
fn fill_circle_gradient(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, stops: &[(f32, Rgba)]) {
    let sg = match RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        r.max(1.0),
        stops.iter().map(|(p, c)| GradientStop::new(*p, c.color())).collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(g) => g,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = sg;
    paint.anti_alias = true;
    if let Some(path) = circle_path(cx, cy, r) {
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn fill_rounded_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: &Rgba) {
    fill_round_rect(pm, x, y, w, h, r, *color);
}

fn stroke_rounded_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: &Rgba, width: f32) {
    stroke_round_rect(pm, x, y, w, h, r, *color, width);
}

/// Vẽ 1 thẻ từ spec JSON, trả PNG bytes. `kind` = loại thẻ (xem dispatch).
pub fn dispatch(spec: &Value) -> Result<Vec<u8>, String> {
    dispatch_with_format(spec, None)
}

/// Vẽ 1 thẻ từ spec JSON, trả JPEG bytes (q88 — nhỏ hơn PNG 10-20x để upload Zalo < 1s).
pub fn dispatch_jpeg(spec: &Value) -> Result<Vec<u8>, String> {
    dispatch_with_format(spec, Some(88))
}

fn png_bytes_to_jpeg(png: Vec<u8>, quality: u8) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let img = image::load_from_memory(&png).map_err(|e| e.to_string())?;
    let rgb = img.to_rgb8();
    let mut buf = Vec::with_capacity(64 * 1024);
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    enc.write_image(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Viền NEXUS dùng chung cho toàn bộ card: accent theo preset + hairline kép.
fn apply_nexus_frame(pm: &mut Pixmap, style: u8) {
    let w = pm.width() as f32;
    let h = pm.height() as f32;
    if w < 48.0 || h < 48.0 { return; }
    let accent = Rgba::from_hex(crate::menu_style::nexus_style_accent_hex(style), 0.88);
    stroke_rounded_rect(pm, s(7.0), s(7.0), w - s(14.0), h - s(14.0), s(16.0), &accent, s(1.8));
    stroke_rounded_rect(pm, s(12.0), s(12.0), w - s(24.0), h - s(24.0), s(13.0), &Rgba::from_hex("#EAF5FF", 0.10), s(0.8));
    fill_rounded_rect(pm, s(24.0), s(9.0), s(92.0), s(19.0), s(9.0), &Rgba::from_hex("#071629", 0.96));
    let fonts = Fonts::load();
    draw_text_mono(pm, &fonts, &format!("NEXUS / {:02}", crate::menu_style::clamp_nexus_style(style)), s(31.0), s(22.0), s(8.0), true, &Rgba::from_hex(crate::menu_style::nexus_style_accent_hex(style), 1.0));
    fill_rect(pm, w - s(76.0), s(7.0), s(50.0), s(2.5), accent);
}

/// Hậu xử lý các renderer trả PNG/JPEG bytes trực tiếp thay vì Pixmap.
fn finalize_nexus_bytes(spec: &Value, bytes: Vec<u8>, jpeg_quality: Option<u8>) -> Result<Vec<u8>, String> {
    if spec.get("cardPack").and_then(|v| v.as_str()) != Some("nexus") { return Ok(bytes); }
    let image = image::load_from_memory(&bytes).map_err(|e| format!("NEXUS frame: không đọc được ảnh: {e}"))?.to_rgba8();
    let (w, h) = image.dimensions();
    let size = IntSize::from_wh(w, h).ok_or_else(|| "NEXUS frame: kích thước ảnh không hợp lệ".to_string())?;
    let mut pm = Pixmap::from_vec(image.into_raw(), size).ok_or_else(|| "NEXUS frame: không tạo được Pixmap".to_string())?;
    apply_nexus_frame(&mut pm, crate::menu_style::nexus_style_id(spec));
    match jpeg_quality { Some(q) => encode_jpeg(&pm, q), None => encode_png(&pm) }
}

fn dispatch_with_format(spec: &Value, jpeg_quality: Option<u8>) -> Result<Vec<u8>, String> {
    // Mục 6: giới hạn render đồng thời theo số nhân CPU — permit giữ
    // suốt lần vẽ (gồm cả encode JPEG/PNG cuối hàm).
    let _render_permit = crate::render_semaphore::acquire();
    let kind = spec
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("menu")
        .to_string();
    let mut pm = match kind.as_str() {
        // Menu: lưới 10 thẻ danh mục (menu.js renderMenuGrid).
        "menu" | "menu_grid" => render_menu_grid(spec),
        // Thẻ folder: 1 danh mục (menu.js renderFolderCard).
        "menu-folder" | "menu_folder" => render_folder_card(spec),
        // Thẻ thông báo (tb) của /style: 1 = Thẻ RTF Hiện Đại (đa tầng,
        // tự hủy 8s), 2 = Minimalist Capsule (1 dòng, mặc định).
        "tb" | "notification" | "tb-card" | "tb_card" => render_tb(spec),
        // Thẻ picker /style — 7 mẫu menu + 2 mẫu tb, ảnh mẫu thật live.
        // (Lệnh /style gọi style_picker::render_style_picker_jpeg trực
        // tiếp; arm này để canvas-render bin và test vẽ được picker.)
        // perf3: JPEG encode trực tiếp từ Pixmap — khỏi vòng PNG Best
        // -> decode -> JPEG (ra byte-identical với đường cũ, đã verify
        // 2026-11-30; picker 1280x1566 (7 mẫu): 342ms thay vì 2299+268ms).
        "style-picker" | "style_picker" => {
            return match jpeg_quality {
                Some(q) => encode_jpeg(&crate::style_picker::render_style_picker(spec), q),
                None => crate::style_picker::render_style_picker_png(spec),
            };
        }
        // Thẻ Bảo vệ nhóm cho /anti trần (ảnh mẫu: lưới toggle 2 cột).
        "anti-panel" | "anti_panel" => render_anti_panel(spec),
        // Thẻ VIP (vip.js renderVipCard).
        "vip" | "vip-card" | "vip_card" => render_vip_card(spec),
        // Thẻ rank / level-up — mẫu 1 (discord-card-canvas): avatar +
        // viền accent, tên accent, số LVL/RANK lớn, thanh XP.
        "rank" | "rank-card" | "rank_card" => render_rank_card(spec),
        // Thẻ card generic (index.js renderCardToFile).
        "card" => render_card(spec),
        // Thẻ hồ sơ thành viên /card (profileCard.js).
        "profile_card" => crate::profile_card::render_profile_card(spec),
        // Thẻ hồ sơ Facebook /infofb — cùng shape name/avatarUrl/rows/link
        // như profile_card (media.rs infofb_card_spec).
        "infofb" => crate::profile_card::render_profile_card(spec),
        // Nhạc (music.js).
        "music-grid" | "music_grid" | "search_grid" | "search" => render_search_grid(spec),
        "music-nowplaying" | "music_nowplaying" | "now_playing" | "nowplaying" => {
            render_now_playing(spec)
        }
        // Chào mừng (welcome.js).
        "welcome" | "goodbye" | "welcome-card" | "welcome_card" => render_welcome_card(spec),
        // Gallery /theme (settings.js renderThemeSettings).
        "theme" | "theme-settings" | "theme_settings" => render_theme_settings(spec),
        // Status (status.js).
        "status" => render_status(spec),
        // Monitoring (monitoring.js).
        "stats" => render_stats(spec),
        "jobs" => render_jobs(spec),
        // Cài đặt (settings.js).
        "events" => render_events(spec),
        "admin" => render_admin(spec),
        // Nhóm đang bật (botGroups.js).
        "bot-groups" | "bot_groups" => render_bot_groups(spec),
        // Bảng xếp hạng chat (topchat.js).
        "topchat" | "top_chat" => render_topchat(spec),
        // Thẻ media (gif/pin/meme/afk) — ảnh + tiêu đề + nguồn.
        "media-card" | "media_card" => render_media_card(spec),
        // Thẻ hỏi AI (/ask) — câu hỏi + lời chào + câu trả lời AI.
        "ask-card" | "ask_card" => render_ask_card(spec),
        // Thẻ kiểm tra API (/checkapi) — header + panel tổng 6 ô +
        // từng nhóm, mỗi dòng 1 API (tên + badge + ms + ghi chú).
        // Luôn Aurora Flat (không theo menuStyle của nhóm).
        "checkapi-card" | "checkapi_card" => render_checkapi_card(spec),
        // Thẻ QR ngân hàng (/mybank) — nền theo mẫu đã chọn + QR BIDV
        // ghép lên bảng trắng (mybank.rs render trực tiếp theo spec).
        // perf3: JPEG encode trực tiếp từ Pixmap — khỏi vòng PNG Best
        // -> decode -> JPEG (ra byte-identical, đã verify 2026-11-30;
        // thẻ 1080x2160: 211ms thay vì 3869+271ms).
        "mybank" => {
            let t = spec.get("template").and_then(|v| v.as_u64()).unwrap_or(1) as u8;
            let flat = crate::menu_style::flat_enabled(spec);
            let bytes = match jpeg_quality {
                Some(q) => encode_jpeg(&crate::mybank::render_mybank_card_pixmap_styled(t, flat)?, q)?,
                None => crate::mybank::render_mybank_card_template_styled(t, flat)?,
            };
            return finalize_nexus_bytes(spec, bytes, jpeg_quality);
        }
        // Thẻ xác nhận /add word — từ cấm vừa thêm + tổng số từ cấm.
        "add-word-result" | "add_word_result" => render_add_word_card(spec),
        "stk-get-result" | "stk_get_result" => render_stk_get_result(spec),
        // Thẻ mã QR (/get qr) — nền Aurora + QR đen trên nền trắng
        // vuông cân giữa + nội dung bên dưới (getqr.rs).
        // perf3: JPEG encode trực tiếp từ Pixmap — khỏi vòng PNG Best
        // -> decode -> JPEG (ra byte-identical, đã verify 2026-11-30).
        "get-qr" | "get_qr" => {
            let bytes = match jpeg_quality {
                Some(q) => encode_jpeg(&crate::getqr::render_getqr_card_pixmap(spec)?, q.max(92))?,
                None => crate::getqr::render_getqr_card(spec)?,
            };
            return finalize_nexus_bytes(spec, bytes, jpeg_quality);
        }
        // Khung Discord /stk: bảng mục + chi tiết 1 mục (ảnh mẫu user
        // 2026-11-27 — lưới mục 3 cột, lưới khung 5×4, theme Aurora).
        "stk-categories" | "stk_categories" => render_stk_categories(spec),
        "stk-category" | "stk_category" => render_stk_category(spec),
        // Top khung /stk theo tuần (lệnh /stk top) + thẻ thông báo ngắn
        // (vd trạng thái random màu — /stk random mau).
        "stk-top" | "stk_top" => render_stk_top(spec),
        "stk-notice" | "stk_notice" => render_stk_notice(spec),
        // Game (caro.js / sam.js / tlmn.js / noituGuide.js / ghepchu.js).
        "caro" => render_caro(spec),
        "sam" => render_sam(spec),
        "tlmn" => render_tlmn(spec),
        "noitu-guide" | "noitu_guide" => render_noitu_guide(spec),
        "ghepchu" | "ghep_chu" => render_ghepchu(spec),
        // Tu Tiên GĐ1 (lệnh /tt) — layout đã duyệt của worker thiết kế
        // (canvas/src/tutien.rs, renderer Canvas thật, banner phủ tên mới).
        // Trả PNG trực tiếp, không qua Pixmap chung như các thẻ khác.
        // perf3: PNG trung gian đã là Fast (`tutien.rs::png`) nên vòng
        // PNG -> JPEG này rẻ (menu Tu Tiên 750x1180: Fast 74ms thay vì
        // Best 1627ms) và JPEG cuối byte-identical với đường Best cũ.
        "tutien" => {
            let png = crate::tutien::render_tutien_spec(spec)?;
            let bytes = match jpeg_quality { Some(q) => png_bytes_to_jpeg(png, q.max(92))?, None => png };
            return finalize_nexus_bytes(spec, bytes, jpeg_quality);
        }
        // Shell thống nhất TEMPLATE 1 mẫu (`canvas::unified`):
        // `spec.family` = tên họ (menu, scl-search, ...). Đường vẽ
        // mẫu/tham chiếu sống của shell; các họ thật vẫn qua renderer
        // riêng của chúng (nay cùng shell phẳng qua primitive chung).
        "unified" => {
            let png = crate::unified::render_unified(spec)?;
            let bytes = match jpeg_quality { Some(q) => png_bytes_to_jpeg(png, q.max(92))?, None => png };
            return finalize_nexus_bytes(spec, bytes, jpeg_quality);
        }
        other => return Err(format!("unknown canvas type: {other}")),
    };
    if spec.get("cardPack").and_then(|v| v.as_str()) == Some("nexus") {
        apply_nexus_frame(&mut pm, crate::menu_style::nexus_style_id(spec));
    }
    match jpeg_quality {
        Some(q) => encode_jpeg(&pm, q),
        None => encode_png(&pm),
    }
}

fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

// ---------------------------------------------------------------------------
// MEDIA-CARD — thẻ ảnh cho /gif, /pin, /meme và thẻ AFK (/afk).
// Spec: { "type": "media-card", "title", "subtitle", "imagePath"?,
//         "source", "footer", "emblem"? }. "imagePath" là đường dẫn file local đã
// tải về (renderer không tải HTTP — như avatar/thumbnail các thẻ khác).
// Không có "imagePath" → thẻ không ảnh: huy hiệu lớn (mặc định "AFK",
// spec "emblem" đổi được — vd /giảadmin dùng "👑") + lý do.
// Khổ 750x527 như menu (round(750*900/1280)).
// ---------------------------------------------------------------------------

/// Vùng ảnh trong thẻ media-card (dùng chung cho bản tĩnh + GIF động).
const MEDIA_IMG_X: f32 = 24.0;
const MEDIA_IMG_Y: f32 = 76.0;
const MEDIA_IMG_W: f32 = 702.0;
const MEDIA_IMG_H: f32 = 360.0;

/// Tối đa frame giữ lại khi vẽ thẻ GIF động.
pub const MAX_GIF_FRAMES: usize = 40;

/// Resize cover (lấp đầy khung, cắt giữa) — khác draw_cover_image
/// (resize thẳng, méo ảnh): giữ đúng tỉ lệ ảnh gốc.
fn cover_resize(img: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 {
        return image::RgbaImage::new(w.max(1), h.max(1));
    }
    let scale = (w as f32 / iw as f32).max(h as f32 / ih as f32);
    let nw = ((iw as f32 * scale).ceil() as u32).max(1);
    let nh = ((ih as f32 * scale).ceil() as u32).max(1);
    let resized = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
    let x = (nw - w) / 2;
    let y = (nh - h) / 2;
    image::imageops::crop_imm(&resized, x, y, w, h).to_image()
}

/// Thẻ media-card: nền Aurora + header (icon bot + tiêu đề + nguồn) +
/// ảnh cover (hoặc huy hiệu AFK) + phụ đề + chân trang.
fn render_media_card(spec: &Value) -> Pixmap {
    // "Aurora Flat" (menuStyle 7 / "flat": true) — nền phẳng, màu cố định.
    if crate::menu_style::flat_enabled(spec) {
        return render_media_card_flat(spec);
    }
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    let opts = BgOptions {
        veil_alpha: [0.025, 0.04, 0.055],
        vignette_alpha: 0.055,
        aurora_strength: 0.22,
        ..Default::default()
    };
    paint_aurora_background_opts(&mut pm, w, h, &opts);

    let pad = s(24.0);
    let title = sanitize_glyphs(get_str(spec, "title").unwrap_or("JOHNTRAN"));
    let subtitle = sanitize_glyphs(get_str(spec, "subtitle").unwrap_or(""));
    let source = sanitize_glyphs(get_str(spec, "source").unwrap_or(""));
    let footer = sanitize_glyphs(get_str(spec, "footer").unwrap_or(""));

    // Header: icon bot + tiêu đề; nguồn (badge) canh phải.
    draw_bot_icon(&mut pm, &fonts, pad + s(20.0), s(38.0), s(20.0));
    draw_text_max(
        &mut pm,
        &fonts,
        &title,
        pad + s(48.0),
        s(46.0),
        w as f32 - pad * 2.0 - s(48.0) - s(110.0),
        s(25.0),
        true,
        &pal.ink,
    );
    if !source.is_empty() {
        draw_text_right_max(
            &mut pm,
            &fonts,
            &source,
            w as f32 - pad,
            s(45.0),
            s(110.0),
            s(15.0),
            true,
            &pal.accent,
        );
    }

    // Vùng ảnh: panel Aurora + ảnh cover bo góc (hoặc huy hiệu AFK).
    panel_aurora(
        &mut pm,
        MEDIA_IMG_X,
        MEDIA_IMG_Y,
        MEDIA_IMG_W,
        MEDIA_IMG_H,
        s(14.0),
        None,
    );
    let has_image = match get_str(spec, "imagePath") {
        Some(path) => {
            if let Ok(img) = load_local_image(path) {
                let cov = cover_resize(&img, MEDIA_IMG_W as u32, MEDIA_IMG_H as u32);
                blend_image_clipped(
                    &mut pm,
                    &cov,
                    MEDIA_IMG_X as i32,
                    MEDIA_IMG_Y as i32,
                    1.0,
                    Clip::RoundRect {
                        x: MEDIA_IMG_X,
                        y: MEDIA_IMG_Y,
                        w: MEDIA_IMG_W,
                        h: MEDIA_IMG_H,
                        r: s(14.0),
                    },
                );
                true
            } else {
                false
            }
        }
        None => false,
    };
    if !has_image {
        if get_str(spec, "imagePath").is_some() {
            // Có imagePath nhưng đọc lỗi → báo ngay trên thẻ (không im).
            draw_text_centered(
                &mut pm,
                &fonts,
                "Không tải được ảnh",
                w as f32 / 2.0,
                MEDIA_IMG_Y + MEDIA_IMG_H / 2.0,
                s(22.0),
                true,
                &pal.mute,
            );
        } else {
            // Thẻ không ảnh (/afk): huy hiệu lớn + lý do wrap giữa.
            // Huy hiệu lấy từ spec "emblem" (vd /giảadmin → "👑" thành ♛
            // sau sanitize); không có thì "AFK" như trước.
            let emblem = sanitize_glyphs(get_str(spec, "emblem").unwrap_or("AFK"));
            let cx = w as f32 / 2.0;
            let cy = MEDIA_IMG_Y + MEDIA_IMG_H / 2.0;
            fill_circle(&mut pm, cx, cy - s(52.0), s(58.0), &Rgba::from_hex("#122c4b", 1.0));
            stroke_circle(
                &mut pm,
                cx,
                cy - s(52.0),
                s(58.0),
                &Rgba::from_hex("#62dcff", 0.8),
                s(2.0),
            );
            draw_text_centered(
                &mut pm,
                &fonts,
                &emblem,
                cx,
                cy - s(34.0),
                s(40.0),
                true,
                &pal.accent,
            );
            if !subtitle.is_empty() {
                let lines = wrap_text_lines(&fonts, &subtitle, s(20.0), false, MEDIA_IMG_W - s(80.0));
                let mut y = cy + s(38.0);
                for line in lines.iter().take(3) {
                    draw_text_centered(&mut pm, &fonts, line, cx, y, s(20.0), false, &pal.ink2);
                    y += s(28.0);
                }
            }
        }
    }

    // Dòng phụ đề (chỉ khi có ảnh — thẻ AFK đã vẽ lý do trong panel).
    if has_image && !subtitle.is_empty() {
        draw_text_max(
            &mut pm,
            &fonts,
            &subtitle,
            pad,
            MEDIA_IMG_Y + MEDIA_IMG_H + s(32.0),
            w as f32 - pad * 2.0,
            s(19.0),
            false,
            &pal.ink2,
        );
    }
    // Chân trang: hint trái, "JOHNTRAN" phải.
    if !footer.is_empty() {
        draw_text_max(
            &mut pm,
            &fonts,
            &footer,
            pad,
            h as f32 - s(16.0),
            w as f32 - pad * 2.0 - s(120.0),
            s(15.0),
            false,
            &pal.mute,
        );
    }
    draw_text_right(
        &mut pm,
        &fonts,
        "JOHNTRAN",
        w as f32 - pad,
        h as f32 - s(16.0),
        s(15.0),
        true,
        &pal.mute,
    );
    pm
}

// ---------------------------------------------------------------------------
// MEDIA-CARD "Aurora Flat" — cùng bố cục/vị trí/kích thước với
// render_media_card (khung ảnh 702x360 lấp bằng ảnh bìa thật như code
// gốc), chỉ đổi: nền phẳng + hairline, panel phẳng + hairline, nguồn +
// chân trang mono, màu chữ cố định (không randomize_text).
// ---------------------------------------------------------------------------
fn render_media_card_flat(spec: &Value) -> Pixmap {
    use crate::menu_style::{FLAT_INK, FLAT_INK2, FLAT_MUTE, FLAT_SURFACE2};
    let fonts = Fonts::load();
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    flat_bg(&mut pm, w, h);

    let pad = s(24.0);
    let title = sanitize_glyphs(get_str(spec, "title").unwrap_or("JOHNTRAN"));
    let subtitle = sanitize_glyphs(get_str(spec, "subtitle").unwrap_or(""));
    let source = sanitize_glyphs(get_str(spec, "source").unwrap_or(""));
    let footer = sanitize_glyphs(get_str(spec, "footer").unwrap_or(""));
    let accent = crate::menu_style::nexus_style_accent(spec);
    let accent_hex = crate::menu_style::nexus_style_accent_hex(crate::menu_style::nexus_style_id(spec));

    // Header: icon bot phẳng + tiêu đề; nguồn (badge) canh phải, mono.
    flat_bot_icon(&mut pm, &fonts, pad + s(20.0), s(38.0), s(20.0));
    draw_text_max(
        &mut pm,
        &fonts,
        &title,
        pad + s(48.0),
        s(46.0),
        w as f32 - pad * 2.0 - s(48.0) - s(110.0),
        s(25.0),
        true,
        &Rgba::from_hex(FLAT_INK, 1.0),
    );
    if !source.is_empty() {
        draw_text_mono_right_max(
            &mut pm,
            &fonts,
            &source,
            w as f32 - pad,
            s(45.0),
            s(110.0),
            s(15.0),
            true,
            &accent,
        );
    }

    // Vùng ảnh: panel phẳng + ảnh cover bo góc (hoặc huy hiệu AFK).
    flat_panel(
        &mut pm,
        MEDIA_IMG_X,
        MEDIA_IMG_Y,
        MEDIA_IMG_W,
        MEDIA_IMG_H,
        s(14.0),
    );
    let has_image = match get_str(spec, "imagePath") {
        Some(path) => {
            if let Ok(img) = load_local_image(path) {
                let cov = cover_resize(&img, MEDIA_IMG_W as u32, MEDIA_IMG_H as u32);
                blend_image_clipped(
                    &mut pm,
                    &cov,
                    MEDIA_IMG_X as i32,
                    MEDIA_IMG_Y as i32,
                    1.0,
                    Clip::RoundRect {
                        x: MEDIA_IMG_X,
                        y: MEDIA_IMG_Y,
                        w: MEDIA_IMG_W,
                        h: MEDIA_IMG_H,
                        r: s(14.0),
                    },
                );
                true
            } else {
                false
            }
        }
        None => false,
    };
    if !has_image {
        if get_str(spec, "imagePath").is_some() {
            // Có imagePath nhưng đọc lỗi → báo ngay trên thẻ (không im).
            draw_text_centered(
                &mut pm,
                &fonts,
                "Không tải được ảnh",
                w as f32 / 2.0,
                MEDIA_IMG_Y + MEDIA_IMG_H / 2.0,
                s(22.0),
                true,
                &Rgba::from_hex(FLAT_MUTE, 1.0),
            );
        } else {
            // Thẻ không ảnh (/afk): huy hiệu lớn + lý do wrap giữa.
            // Vòng tròn phẳng #16273f thay #122c4b; màu chữ cố định.
            let emblem = sanitize_glyphs(get_str(spec, "emblem").unwrap_or("AFK"));
            let cx = w as f32 / 2.0;
            let cy = MEDIA_IMG_Y + MEDIA_IMG_H / 2.0;
            fill_circle(&mut pm, cx, cy - s(52.0), s(58.0), &Rgba::from_hex(FLAT_SURFACE2, 1.0));
            stroke_circle(
                &mut pm,
                cx,
                cy - s(52.0),
                s(58.0),
                &Rgba::from_hex(accent_hex, 0.8),
                s(2.0),
            );
            draw_text_centered(
                &mut pm,
                &fonts,
                &emblem,
                cx,
                cy - s(34.0),
                s(40.0),
                true,
                &accent,
            );
            if !subtitle.is_empty() {
                let lines = wrap_text_lines(&fonts, &subtitle, s(20.0), false, MEDIA_IMG_W - s(80.0));
                let mut y = cy + s(38.0);
                for line in lines.iter().take(3) {
                    draw_text_centered(&mut pm, &fonts, line, cx, y, s(20.0), false, &Rgba::from_hex(FLAT_INK2, 1.0));
                    y += s(28.0);
                }
            }
        }
    }

    // Dòng phụ đề (chỉ khi có ảnh — thẻ AFK đã vẽ lý do trong panel).
    if has_image && !subtitle.is_empty() {
        draw_text_max(
            &mut pm,
            &fonts,
            &subtitle,
            pad,
            MEDIA_IMG_Y + MEDIA_IMG_H + s(32.0),
            w as f32 - pad * 2.0,
            s(19.0),
            false,
            &Rgba::from_hex(FLAT_INK2, 1.0),
        );
    }
    // Chân trang: hint trái + "JOHNTRAN" phải — cả hai mono.
    if !footer.is_empty() {
        draw_text_mono_max(
            &mut pm,
            &fonts,
            &footer,
            pad,
            h as f32 - s(16.0),
            w as f32 - pad * 2.0 - s(120.0),
            s(15.0),
            false,
            &Rgba::from_hex(FLAT_MUTE, 1.0),
        );
    }
    draw_text_mono_right(
        &mut pm,
        &fonts,
        "JOHNTRAN",
        w as f32 - pad,
        h as f32 - s(16.0),
        s(15.0),
        true,
        &Rgba::from_hex(FLAT_MUTE, 1.0),
    );
    pm
}

// ---------------------------------------------------------------------------
// ASK-CARD — thẻ trả lời /ask: câu hỏi + lời chào + câu trả lời AI.
// Spec: { "type": "ask-card", "question", "greeting", "answer",
//         "provider", "footer"? }. Chiều cao ĐỘNG theo số dòng câu trả
// lời (đo như render_card): câu hỏi tối đa 2 dòng, câu trả lời tối đa
// ASK_ANSWER_MAX_LINES dòng — thừa thì cắt + ghi chú "hỏi lại để xem
// tiếp" (câu trả lời dài vẫn đọc được phần đầu). Render chữ thuần
// tiny-skia nên nhanh (chục ms) — chậm ở đây là gọi API AI, không
// phải vẽ thẻ.
// ---------------------------------------------------------------------------

/// Số dòng tối đa của câu trả lời trên thẻ /ask.
pub const ASK_ANSWER_MAX_LINES: usize = 26;

/// Thẻ xác nhận /add word — từ cấm vừa thêm (chữ lớn, căn giữa) +
/// tổng số từ cấm hiện có + ghi chú Anti-Word.
/// Spec: { "type": "add-word-result", "word", "total" }.
// ---------------------------------------------------------------------------
fn render_add_word_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let word = sanitize_glyphs(get_str(spec, "word").unwrap_or(""));
    let total = spec.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
    let w = WIDTH;
    let pad = s(30.0);
    let content_w = w as f32 - pad * 2.0;
    let cx = w as f32 / 2.0;

    // Từ cấm: tối đa 2 dòng (từ/cụm dài thì wrap, giữ thẻ gọn).
    let word_lines: Vec<String> = wrap_text_lines(&fonts, &word, s(30.0), true, content_w)
        .into_iter()
        .take(2)
        .collect();
    let word_lines = if word_lines.is_empty() {
        vec!["(trống)".to_string()]
    } else {
        word_lines
    };
    let total_text = format!("Tổng số từ cấm: {}", fmt_vi(total));

    let mut content_h = s(66.0); // header
    content_h += word_lines.len() as f32 * s(42.0);
    content_h += s(12.0);
    content_h += s(30.0); // dòng tổng số
    content_h += s(12.0);
    content_h += s(26.0); // ghi chú
    content_h += s(20.0); // đệm dưới
    let h = (content_h.max(s(230.0)) as u32).max(1);
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    // Header: icon bot + "ĐÃ THÊM TỪ CẤM" + dấu tick xanh canh phải.
    draw_bot_icon(&mut pm, &fonts, pad + s(20.0), s(38.0), s(20.0));
    draw_text_max(
        &mut pm,
        &fonts,
        "ĐÃ THÊM TỪ CẤM",
        pad + s(48.0),
        s(46.0),
        content_w - s(48.0) - s(60.0),
        s(25.0),
        true,
        &pal.ink,
    );
    draw_text_right(
        &mut pm,
        &fonts,
        "✅",
        w as f32 - pad,
        s(46.0),
        s(25.0),
        true,
        &pal.green,
    );

    // Từ vừa thêm, chữ lớn căn giữa.
    let mut y = s(66.0) + s(38.0);
    for line in &word_lines {
        draw_text_centered(&mut pm, &fonts, line, cx, y, s(30.0), true, &pal.accent);
        y += s(42.0);
    }
    y += s(12.0);
    draw_text_centered(
        &mut pm,
        &fonts,
        &total_text,
        cx,
        y,
        s(20.0),
        false,
        &pal.ink,
    );
    y += s(30.0) + s(12.0);
    draw_text_centered(
        &mut pm,
        &fonts,
        "Tin chứa từ này sẽ bị Anti xóa (khi bật Anti-Word).",
        cx,
        y,
        s(16.0),
        false,
        &pal.mute,
    );
    pm
}

fn render_ask_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let question = sanitize_glyphs(get_str(spec, "question").unwrap_or(""));
    let greeting = sanitize_glyphs(get_str(spec, "greeting").unwrap_or(""));
    let answer = sanitize_glyphs(get_str(spec, "answer").unwrap_or(""));
    let provider = sanitize_glyphs(get_str(spec, "provider").unwrap_or("AI"));
    let footer = sanitize_glyphs(get_str(spec, "footer").unwrap_or(""));

    let pad = s(30.0);
    let content_w = w as f32 - pad * 2.0;
    // Câu hỏi: tối đa 2 dòng (giữ thẻ gọn).
    let q_lines: Vec<String> = wrap_text_lines(
        &fonts,
        &format!("❓ {question}"),
        s(19.0),
        true,
        content_w,
    )
    .into_iter()
    .take(2)
    .collect();
    // Câu trả lời: tách theo \n rồi wrap từng đoạn (giữ ngắt dòng
    // của AI — vd danh sách); dòng trống giữ làm dòng trống.
    // DỪNG WRAP SỚM khi đã đủ 26 dòng + 1 (chỉ cần biết có bị cắt):
    // câu trả lời 200 dòng mà wrap hết rồi mới cắt thì render mất
    // ~14s trong debug (đo 2026-11-27), trong khi thẻ chỉ vẽ 26 dòng.
    let mut a_lines: Vec<String> = Vec::new();
    for para in answer.split('\n') {
        if para.trim().is_empty() {
            a_lines.push(String::new());
            continue;
        }
        a_lines.extend(wrap_text_lines(&fonts, para, s(19.0), false, content_w));
        if a_lines.len() > ASK_ANSWER_MAX_LINES {
            break;
        }
    }
    if a_lines.is_empty() {
        a_lines.push("AI không trả về nội dung.".to_string());
    }
    let truncated = a_lines.len() > ASK_ANSWER_MAX_LINES;
    let a_lines: Vec<String> = a_lines.into_iter().take(ASK_ANSWER_MAX_LINES).collect();

    // Đo chiều cao như render_card.
    let mut content_h = s(66.0); // header
    content_h += q_lines.len() as f32 * s(27.0);
    content_h += s(10.0);
    if !greeting.is_empty() {
        content_h += s(30.0);
    }
    content_h += s(14.0); // panel top pad
    content_h += a_lines.len() as f32 * s(27.0);
    if truncated {
        content_h += s(27.0);
    }
    content_h += s(14.0); // panel bottom pad
    content_h += s(44.0); // footer
    let h = (content_h.max(s(230.0)) as u32).max(1);
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    // Header: icon bot + "HỎI AI" + provider thắng canh phải.
    draw_bot_icon(&mut pm, &fonts, pad + s(20.0), s(38.0), s(20.0));
    draw_text_max(
        &mut pm,
        &fonts,
        "HỎI AI",
        pad + s(48.0),
        s(46.0),
        content_w - s(48.0) - s(200.0),
        s(25.0),
        true,
        &pal.ink,
    );
    if !provider.is_empty() {
        draw_text_right_max(
            &mut pm,
            &fonts,
            &provider,
            w as f32 - pad,
            s(45.0),
            s(200.0),
            s(15.0),
            true,
            &pal.accent,
        );
    }

    let mut y = s(66.0);
    // Câu hỏi.
    for ln in &q_lines {
        draw_text(&mut pm, &fonts, ln, pad, y + s(20.0), s(19.0), true, &pal.ink2);
        y += s(27.0);
    }
    y += s(10.0);
    // Lời chào theo vai trò (code gắn — đứng TRƯỚC câu trả lời).
    if !greeting.is_empty() {
        draw_text(&mut pm, &fonts, &greeting, pad, y + s(20.0), s(20.0), true, &pal.accent);
        y += s(30.0);
    }
    // Panel câu trả lời.
    let panel_h = s(14.0)
        + a_lines.len() as f32 * s(27.0)
        + if truncated { s(27.0) } else { 0.0 }
        + s(14.0);
    panel_aurora(&mut pm, pad, y, content_w, panel_h, s(12.0), None);
    let mut ly = y + s(14.0);
    for ln in &a_lines {
        if !ln.is_empty() {
            draw_text(
                &mut pm,
                &fonts,
                ln,
                pad + s(16.0),
                ly + s(20.0),
                s(19.0),
                false,
                &pal.ink,
            );
        }
        ly += s(27.0);
    }
    if truncated {
        draw_text(
            &mut pm,
            &fonts,
            "… (câu trả lời còn dài — hỏi lại để xem tiếp)",
            pad + s(16.0),
            ly + s(20.0),
            s(16.0),
            false,
            &pal.mute,
        );
    }
    // Chân trang: hint trái, "JOHNTRAN" phải.
    let fy = h as f32 - s(16.0);
    if !footer.is_empty() {
        draw_text_max(
            &mut pm,
            &fonts,
            &footer,
            pad,
            fy,
            content_w - s(120.0),
            s(15.0),
            false,
            &pal.mute,
        );
    }
    draw_text_right(&mut pm, &fonts, "JOHNTRAN", w as f32 - pad, fy, s(15.0), true, &pal.mute);
    pm
}

/// Nhãn + màu badge theo trạng thái check (Flat: OK xanh lá,
/// WARN vàng, FAIL đỏ Aurora, CHƯA CẤU HÌNH xám mute).
fn checkapi_status_label_color(status: &str) -> (&'static str, Rgba) {
    use crate::menu_style::{FLAT_GOLD, FLAT_GREEN, FLAT_MUTE};
    match status {
        "ok" => ("OK", Rgba::from_hex(FLAT_GREEN, 1.0)),
        "warn" => ("WARN", Rgba::from_hex(FLAT_GOLD, 1.0)),
        "nokey" => ("CHƯA CẤU HÌNH", Rgba::from_hex(FLAT_MUTE, 1.0)),
        _ => ("FAIL", Rgba::from_hex("#ff7188", 1.0)),
    }
}

/// Thẻ kiểm tra API (/checkapi) — Aurora Flat, bố cục theo thẻ mẫu
/// user gửi (CHỈ lấy bố cục, không copy branding):
/// header (icon + "KIỂM TRA API" + pill tỉ lệ sống góc phải trên) +
/// panel tổng 6 ô (SỐNG/CẢNH BÁO/LỖI/KEY/TB/TỔNG) + từng nhóm, mỗi
/// dòng 1 API (tên + badge OK/WARN/FAIL/CHƯA CẤU HÌNH + ms + ghi chú
/// "lệnh dùng · chi tiết").
/// Spec: { "type": "checkapi-card", "filter", "checks": [{ "group",
/// "name", "usedBy", "status": "ok"|"warn"|"fail"|"nokey", "ms",
/// "detail" }] }. Chiều cao động theo số check; nhóm theo thứ tự
/// AI → Media → Zalo → Khác, trong nhóm giữ thứ tự spec.
fn render_checkapi_card(spec: &Value) -> Pixmap {
    use crate::menu_style::{FLAT_ACCENT, FLAT_GOLD, FLAT_GREEN, FLAT_INK, FLAT_INK2, FLAT_MUTE};
    let fonts = Fonts::load();
    let w = WIDTH;
    let pad = s(24.0);
    let content_w = w as f32 - pad * 2.0;
    let ink = Rgba::from_hex(FLAT_INK, 1.0);
    let ink2 = Rgba::from_hex(FLAT_INK2, 1.0);
    let mute = Rgba::from_hex(FLAT_MUTE, 1.0);
    let accent = Rgba::from_hex(FLAT_ACCENT, 1.0);
    let green = Rgba::from_hex(FLAT_GREEN, 1.0);
    let gold = Rgba::from_hex(FLAT_GOLD, 1.0);
    let red = Rgba::from_hex("#ff7188", 1.0);

    struct Row {
        group: String,
        name: String,
        used_by: String,
        status: String,
        ms: u64,
        detail: String,
    }
    let mut rows: Vec<Row> = Vec::new();
    for c in get_arr(spec, "checks") {
        rows.push(Row {
            group: get_str(c, "group").unwrap_or("Khác").to_string(),
            name: sanitize_glyphs(get_str(c, "name").unwrap_or("?")),
            used_by: sanitize_glyphs(get_str(c, "usedBy").unwrap_or("")),
            status: get_str(c, "status").unwrap_or("fail").to_string(),
            ms: get_i64(c, "ms", 0).max(0) as u64,
            detail: sanitize_glyphs(get_str(c, "detail").unwrap_or("")),
        });
    }
    let groups: [&str; 4] = ["AI", "Media", "Zalo", "Khác"];
    let group_rows = |g: &str| -> Vec<&Row> {
        rows.iter().filter(|r| r.group == g).collect()
    };
    let shown_groups: Vec<&str> = groups
        .iter()
        .copied()
        .filter(|g| !group_rows(g).is_empty())
        .collect();
    let total = rows.len();
    let ok_n = rows.iter().filter(|r| r.status == "ok").count();
    let warn_n = rows.iter().filter(|r| r.status == "warn").count();
    let fail_n = rows.iter().filter(|r| r.status == "fail").count();
    let nokey_n = rows.iter().filter(|r| r.status == "nokey").count();
    let avg_ms = if total > 0 {
        rows.iter().map(|r| r.ms).sum::<u64>() / total as u64
    } else {
        0
    };

    // Đo chiều cao: header + panel tổng + mỗi nhóm (tiêu đề + panel
    // rows) + chân trang.
    let row_h = s(50.0);
    let mut content_h = s(58.0); // header
    content_h += s(64.0) + s(14.0); // panel tổng + khe
    for g in &shown_groups {
        content_h += s(28.0); // tiêu đề nhóm
        content_h += s(12.0) + group_rows(g).len() as f32 * row_h + s(12.0); // panel nhóm
        content_h += s(10.0); // khe giữa nhóm
    }
    content_h += s(26.0); // chân trang
    content_h += s(16.0); // đệm dưới
    let h = (content_h.max(s(230.0)) as u32).max(1);
    let mut pm = new_pixmap(w, h);
    flat_bg(&mut pm, w, h);

    let mut y = s(22.0);
    // Header: icon bot phẳng + tiêu đề + pill tỉ lệ sống góc phải.
    let icon_r = s(22.0);
    flat_bot_icon(&mut pm, &fonts, pad + icon_r, y + icon_r, icon_r);
    draw_text(
        &mut pm,
        &fonts,
        "KIỂM TRA API",
        pad + s(54.0),
        y + s(15.0),
        s(22.0),
        true,
        &ink,
    );
    draw_text_mono(
        &mut pm,
        &fonts,
        "JOHNTRAN-RS · /checkapi",
        pad + s(54.0),
        y + s(34.0),
        s(10.5),
        false,
        &mute,
    );
    let pill_text = format!("{ok_n}/{total} SỐNG");
    let pill_tw = measure_text_mono(&fonts, &pill_text, s(12.0), true);
    let pill_w = pill_tw + s(20.0);
    let pill_h = s(26.0);
    let pill_x = w as f32 - pad - pill_w;
    let pill_y = y + s(8.0);
    fill_rounded_rect(
        &mut pm,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        s(13.0),
        &Rgba::from_hex(FLAT_ACCENT, 0.12),
    );
    stroke_rounded_rect(
        &mut pm,
        pill_x,
        pill_y,
        pill_w,
        pill_h,
        s(13.0),
        &Rgba::from_hex(FLAT_ACCENT, 0.65),
        s(1.0),
    );
    draw_text_mono_centered(
        &mut pm,
        &fonts,
        &pill_text,
        pill_x + pill_w / 2.0,
        pill_y + s(18.0),
        s(12.0),
        true,
        &accent,
    );
    y += s(58.0);

    // Panel tổng: 6 ô SỐNG / CẢNH BÁO / LỖI / KEY / TB / TỔNG.
    let sum_h = s(64.0);
    flat_panel(&mut pm, pad, y, content_w, sum_h, s(12.0));
    let cells: [(&str, String, Rgba); 6] = [
        ("SỐNG", ok_n.to_string(), green),
        ("CẢNH BÁO", warn_n.to_string(), gold),
        ("LỖI", fail_n.to_string(), red),
        ("KEY", nokey_n.to_string(), mute),
        ("TB", format!("{avg_ms}ms"), accent),
        ("TỔNG", total.to_string(), ink),
    ];
    let cell_w = content_w / 6.0;
    for (i, (label, value, color)) in cells.iter().enumerate() {
        let cx = pad + cell_w * (i as f32 + 0.5);
        draw_text_centered(
            &mut pm,
            &fonts,
            value,
            cx,
            y + s(30.0),
            s(20.0),
            true,
            color,
        );
        draw_text_mono_centered(
            &mut pm,
            &fonts,
            label,
            cx,
            y + s(50.0),
            s(9.5),
            false,
            &mute,
        );
    }
    y += sum_h + s(14.0);

    // Từng nhóm: tiêu đề + panel rows (mỗi dòng 1 API).
    for g in &shown_groups {
        let grows = group_rows(g);
        let g_ok = grows.iter().filter(|r| r.status == "ok").count();
        draw_text(
            &mut pm,
            &fonts,
            &g.to_uppercase(),
            pad,
            y + s(18.0),
            s(15.0),
            true,
            &ink2,
        );
        draw_text_mono_right(
            &mut pm,
            &fonts,
            &format!("{g_ok}/{} sống", grows.len()),
            w as f32 - pad,
            y + s(18.0),
            s(12.0),
            false,
            &accent,
        );
        y += s(28.0);
        let panel_h = s(12.0) + grows.len() as f32 * row_h + s(12.0);
        flat_panel(&mut pm, pad, y, content_w, panel_h, s(12.0));
        let mut ry = y + s(12.0);
        for (ri, r) in grows.iter().enumerate() {
            if ri > 0 {
                // Vạch hairline phân cách 2 dòng.
                fill_rect(
                    &mut pm,
                    pad + s(14.0),
                    ry,
                    content_w - s(28.0),
                    s(1.0),
                    crate::menu_style::flat_hairline(),
                );
            }
            let (badge, badge_color) = checkapi_status_label_color(&r.status);
            let badge_tw = measure_text_mono(&fonts, badge, s(10.0), true);
            let badge_w = badge_tw + s(16.0);
            let badge_h = s(20.0);
            let badge_x = w as f32 - pad - s(14.0) - badge_w;
            let badge_y = ry + s(5.0);
            let ms_text = format!("{}ms", r.ms);
            let ms_w = measure_text_mono(&fonts, &ms_text, s(12.0), false);
            let name_max = (badge_x - s(10.0) - ms_w - s(10.0)) - (pad + s(14.0));
            draw_text_max(
                &mut pm,
                &fonts,
                &r.name,
                pad + s(14.0),
                ry + s(20.0),
                name_max.max(s(40.0)),
                s(16.0),
                true,
                &ink,
            );
            draw_text_mono_right(
                &mut pm,
                &fonts,
                &ms_text,
                badge_x - s(10.0),
                ry + s(20.0),
                s(12.0),
                false,
                &ink2,
            );
            fill_rounded_rect(
                &mut pm,
                badge_x,
                badge_y,
                badge_w,
                badge_h,
                s(10.0),
                &Rgba::from_hex(
                    match r.status.as_str() {
                        "ok" => FLAT_GREEN,
                        "warn" => FLAT_GOLD,
                        "nokey" => FLAT_MUTE,
                        _ => "#ff7188",
                    },
                    0.16,
                ),
            );
            stroke_rounded_rect(
                &mut pm,
                badge_x,
                badge_y,
                badge_w,
                badge_h,
                s(10.0),
                &badge_color,
                s(1.0),
            );
            draw_text_mono_centered(
                &mut pm,
                &fonts,
                badge,
                badge_x + badge_w / 2.0,
                badge_y + s(14.0),
                s(10.0),
                true,
                &badge_color,
            );
            let note = if r.used_by.is_empty() {
                r.detail.clone()
            } else if r.detail.is_empty() {
                r.used_by.clone()
            } else {
                format!("{} · {}", r.used_by, r.detail)
            };
            draw_text_mono_max(
                &mut pm,
                &fonts,
                &note,
                pad + s(14.0),
                ry + s(40.0),
                content_w - s(28.0),
                s(10.5),
                false,
                &mute,
            );
            ry += row_h;
        }
        y += panel_h + s(10.0);
    }

    // Chân trang: giờ kiểm tra + gợi ý lọc nhóm.
    draw_text_mono_centered(
        &mut pm,
        &fonts,
        &format!(
            "Kiểm tra lúc {} · timeout 5s/check · /checkapi ai | media | zalo",
            hcm_clock()
        ),
        w as f32 / 2.0,
        h as f32 - s(16.0),
        s(10.0),
        false,
        &mute,
    );
    pm
}

fn pixmap_to_rgba(pm: &Pixmap) -> image::RgbaImage {
    let (w, h) = (pm.width(), pm.height());
    let mut raw = Vec::with_capacity((w * h * 4) as usize);
    // tiny-skia lưu pixel premultiplied dạng byte [r, g, b, a].
    for px in pm.data().chunks_exact(4) {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        if a == 0 {
            raw.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            raw.extend_from_slice(&[r, g, b, 255]);
        } else {
            let inv = 255.0 / a as f32;
            raw.push(((r as f32 * inv).round() as u32).min(255) as u8);
            raw.push(((g as f32 * inv).round() as u32).min(255) as u8);
            raw.push(((b as f32 * inv).round() as u32).min(255) as u8);
            raw.push(a);
        }
    }
    image::RgbaImage::from_raw(w, h, raw).unwrap_or_else(|| image::RgbaImage::new(w, h))
}

/// Pixmap menu (style theo `"menuStyle"` trong spec) — picker /style vẽ
/// thumbnail live từ renderer thật, không dùng ảnh PNG mẫu.
pub(crate) fn menu_pixmap(spec: &Value) -> Pixmap {
    render_menu_grid(spec)
}

/// Pixmap thẻ tb (theo `"tbStyle"`) — picker /style vẽ thumbnail live.
pub(crate) fn tb_pixmap(spec: &Value) -> Pixmap {
    render_tb(spec)
}

/// Pixmap → RgbaImage (dùng chung với render_media_gif) để picker
/// resize/blend thumbnail.
pub(crate) fn pixmap_to_rgba_image(pm: &Pixmap) -> image::RgbaImage {
    pixmap_to_rgba(pm)
}

/// Writer gom bytes vào Vec dùng chung — GifEncoder của crate image
/// không có into_inner nên không lấy lại được buffer sau khi encode.
struct SharedVec(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

impl std::io::Write for SharedVec {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Vẽ thẻ media-card ĐỘNG cho /gif: decode GIF gốc, vẽ khung Aurora
/// (tiêu đề + chân trang) 1 lần rồi blend từng frame vào vùng ảnh,
/// encode lại thành GIF lặp vô hạn. Giữ animation của GIF gốc (delay
/// từng frame, clamp 20–1000ms); GIF dài thì lấy mẫu đều tối đa
/// MAX_GIF_FRAMES frame. Trả bytes GIF (không phải PNG).
pub fn render_media_gif(spec: &Value, gif_path: &std::path::Path) -> Result<Vec<u8>, String> {
    // Mục 6: GIF động vẽ tới 40 frame — cũng chiếm 1 permit render.
    let _render_permit = crate::render_semaphore::acquire();
    use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
    use image::{AnimationDecoder, Delay, Frame as ImgFrame};

    let data = std::fs::read(gif_path).map_err(|e| e.to_string())?;
    let decoder = GifDecoder::new(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
    let frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|e| e.to_string())?;
    if frames.is_empty() {
        return Err("GIF không có frame nào".to_string());
    }
    // Thẻ nền: cùng spec nhưng bỏ ảnh (khung + tiêu đề + chân trang).
    let mut base_spec = spec.clone();
    if let Some(obj) = base_spec.as_object_mut() {
        obj.remove("imagePath");
    }
    let mut base = render_media_card(&base_spec);
    if spec.get("cardPack").and_then(|v| v.as_str()) == Some("nexus") {
        apply_nexus_frame(&mut base, crate::menu_style::nexus_style_id(spec));
    }

    // Lấy mẫu đều khi GIF dài hơn cap.
    let idxs: Vec<usize> = if frames.len() <= MAX_GIF_FRAMES {
        (0..frames.len()).collect()
    } else {
        (0..MAX_GIF_FRAMES)
            .map(|i| i * frames.len() / MAX_GIF_FRAMES)
            .collect()
    };
    let mut out_frames: Vec<ImgFrame> = Vec::with_capacity(idxs.len());
    for i in idxs {
        let f = &frames[i];
        let (num, den) = f.delay().numer_denom_ms();
        let ms = (num as f64 / den.max(1) as f64).round() as u64;
        let ms = ms.clamp(20, 1000);
        let cov = cover_resize(f.buffer(), MEDIA_IMG_W as u32, MEDIA_IMG_H as u32);
        let mut pm = base.clone();
        blend_image_clipped(
            &mut pm,
            &cov,
            MEDIA_IMG_X as i32,
            MEDIA_IMG_Y as i32,
            1.0,
            Clip::RoundRect {
                x: MEDIA_IMG_X,
                y: MEDIA_IMG_Y,
                w: MEDIA_IMG_W,
                h: MEDIA_IMG_H,
                r: s(14.0),
            },
        );
        let rgba = pixmap_to_rgba(&pm);
        out_frames.push(ImgFrame::from_parts(
            rgba,
            0,
            0,
            Delay::from_numer_denom_ms(ms as u32, 1),
        ));
    }

    let shared = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut enc = GifEncoder::new(SharedVec(shared.clone()));
    enc.set_repeat(Repeat::Infinite)
        .map_err(|e| e.to_string())?;
    enc.encode_frames(out_frames).map_err(|e| e.to_string())?;
    drop(enc);
    let out = shared.borrow().clone();
    Ok(out)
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

/// "1.0.0" -> "v1.0.0"; "v1.0.0" giữ nguyên — JS luôn vẽ "v"+botVersion
/// (menu.js/status.js footer). Dùng cho menu, status, folder.
fn version_display(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        "v1.0.0".to_string()
    } else if t.starts_with('v') || t.starts_with('V') {
        t.to_string()
    } else {
        format!("v{t}")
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

/// Vẽ avatar tròn: ảnh local nếu có; không thì monogram (initials).
/// Monogram là fallback riêng của Rust (không tải HTTP) — JS tải ảnh thật.
fn draw_avatar(pm: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, d: f32, name: &str, path: Option<&str>) {
    let mut drew = false;
    if let Some(p) = path {
        if let Ok(img) = load_local_image(p) {
            let r = d / 2.0;
            let resized = image::imageops::resize(
                &img,
                d.max(1.0) as u32,
                d.max(1.0) as u32,
                image::imageops::FilterType::Triangle,
            );
            blend_image_clipped(
                pm,
                &resized,
                (cx - r) as i32,
                (cy - r) as i32,
                1.0,
                Clip::Circle { cx, cy, r },
            );
            drew = true;
        }
    }
    if !drew {
        // Fallback phẳng TEMPLATE §4: monogram trên vòng tròn phẳng
        // SURFACE2 + viền accent (không gradient như trước).
        let r = d / 2.0;
        fill_circle(pm, cx, cy, r, &Rgba::from_hex("#16273f", 1.0));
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

/// Cache ảnh đã decode theo (đường dẫn, mtime, kích thước file): mỗi
/// /menu, /status... trước đây đọc + decode lại ảnh nền JPEG 1280px
/// (vài chục–vài trăm ms) trong khi ảnh nền hiếm khi đổi. Key gồm
/// mtime + len nên file nền bị thay (vd /theme tải ảnh mới đè lên)
/// sẽ tự miss cache. LRU tối đa 32 mục + ~192MB (perf2: trước đây
/// cap 6 rồi `clear()` toàn bộ khi đầy — vừa nạp đủ 6 ảnh thì lần
/// render sau lại decode lại từ đầu); đầy thì đuổi từng mục cũ nhất.
static IMAGE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        LruCache<String, (std::time::SystemTime, u64, std::sync::Arc<image::RgbaImage>)>,
    >,
> = std::sync::OnceLock::new();

fn image_cache() -> &'static std::sync::Mutex<
    LruCache<String, (std::time::SystemTime, u64, std::sync::Arc<image::RgbaImage>)>,
> {
    IMAGE_CACHE.get_or_init(|| {
        std::sync::Mutex::new(LruCache::new(32, 192 * 1024 * 1024))
    })
}

/// Đọc ảnh local (JPEG/PNG) thành RgbaImage. None nếu đọc lỗi.
fn load_local_image(path: &str) -> Result<image::RgbaImage, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mtime = meta.modified().map_err(|e| e.to_string())?;
    let len = meta.len();
    if let Ok(mut cache) = image_cache().lock() {
        if let Some((cached_mtime, cached_len, img)) =
            cache.get(&path.to_string()).map(|(m, l, img)| (*m, *l, img.clone()))
        {
            if cached_mtime == mtime && cached_len == len {
                return Ok((*img).clone());
            }
        }
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    if let Ok(mut cache) = image_cache().lock() {
        let bytes = (rgba.width() as usize) * (rgba.height() as usize) * 4;
        cache.insert(
            path.to_string(),
            (mtime, len, std::sync::Arc::new(rgba.clone())),
            bytes,
        );
    }
    Ok(rgba)
}

/// Vẽ ảnh local vừa khung (cover crop): resize rồi blend có cắt bo góc/tròn.
fn draw_cover_image(pm: &mut Pixmap, path: &str, x: f32, y: f32, w: f32, h: f32, clip: Clip) -> bool {
    let Ok(img) = load_local_image(path) else {
        return false;
    };
    let resized = image::imageops::resize(
        &img,
        w.max(1.0) as u32,
        h.max(1.0) as u32,
        image::imageops::FilterType::Triangle,
    );
    blend_image_clipped(pm, &resized, x as i32, y as i32, 1.0, clip);
    true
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

/// Icon bot: vòng tròn phẳng SURFACE2 + chữ "J" — TEMPLATE §4
/// (không gradient như JS drawBotIcon cũ).
fn draw_bot_icon(pm: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, r: f32) {
    fill_circle(pm, cx, cy, r, &Rgba::from_hex("#16273f", 1.0));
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
/// NEXUS command center: bố cục riêng, thay hẳn menu Classic khi chọn pack NEXUS.
fn render_menu_nexus(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let w = WIDTH;
    let (tiles, total) = menu_tiles(spec);
    let rows = ((tiles.len() + 1) / 2).max(1);
    let pad = s(24.0);
    let gap = s(12.0);
    let card_h = s(82.0);
    let grid_top = s(188.0);
    let grid_bottom = grid_top + rows as f32 * card_h + rows.saturating_sub(1) as f32 * gap;
    let footer_y = grid_bottom + s(14.0);
    let h = (footer_y + s(64.0)).ceil() as u32;
    let mut pm = new_pixmap(w, h);
    let style_id = crate::menu_style::nexus_style_id(spec);
    let accent = crate::menu_style::nexus_style_accent(spec);
    paint_aurora_background_opts(
        &mut pm, w, h,
        &BgOptions {
            veil_alpha: [0.06, 0.09, 0.13],
            vignette_alpha: 0.12,
            aurora_strength: match style_id { 3 | 6 | 8 => 0.58, 4 | 7 => 0.20, _ => 0.40 },
            ..Default::default()
        },
    );

    // Hero panel + HUD header.
    fill_rounded_rect(&mut pm, pad, s(18.0), w as f32 - 2.0 * pad, s(124.0), s(20.0), &Rgba::from_hex("#071629", 0.90));
    stroke_rounded_rect(&mut pm, pad, s(18.0), w as f32 - 2.0 * pad, s(124.0), s(20.0), &accent.a(0.62), s(1.4));
    fill_rounded_rect(&mut pm, pad + s(18.0), s(18.0), s(116.0), s(3.0), s(1.5), &accent);
    draw_text_mono(&mut pm, &fonts, "JOHNTRAN-RS  /  NEXUS INTERFACE", pad + s(20.0), s(48.0), s(9.0), true, &accent);
    draw_text_shadowed(&mut pm, &fonts, "COMMAND CENTER", pad + s(20.0), s(83.0), s(27.0), true, &Rgba::from_hex("#F4F8FF", 1.0));
    draw_text(&mut pm, &fonts, "A unified control surface for every bot command", pad + s(20.0), s(108.0), s(10.5), false, &Rgba::from_hex("#AFC2D9", 1.0));
    let clock = hcm_clock();
    let cw = measure_text_mono(&fonts, &clock, s(20.0), true);
    draw_text_mono(&mut pm, &fonts, &clock, w as f32 - pad - s(20.0) - cw, s(61.0), s(20.0), true, &Rgba::from_hex("#F4F8FF", 1.0));
    draw_text_mono(&mut pm, &fonts, &format!("STYLE {:02} / 08", style_id), w as f32 - pad - s(122.0), s(89.0), s(9.0), true, &accent);
    fill_circle(&mut pm, w as f32 - pad - s(23.0), s(111.0), s(3.5), &Rgba::from_hex("#3DDC97", 1.0));
    draw_text_right(&mut pm, &fonts, "SYSTEM ONLINE", w as f32 - pad - s(34.0), s(115.0), s(8.5), true, &Rgba::from_hex("#B7C9DD", 1.0));

    draw_text_mono(&mut pm, &fonts, "COMMAND CATEGORIES", pad + s(2.0), s(169.0), s(10.0), true, &accent);
    let counts = format!("{} MODULES  /  {} COMMANDS", tiles.len(), total);
    draw_text_mono_right(&mut pm, &fonts, &counts, w as f32 - pad, s(169.0), s(9.0), false, &Rgba::from_hex("#AFC2D9", 1.0));

    // Lưới 2 cột dạng glass tiles, có số, icon, mô tả và chip số lệnh.
    let card_w = (w as f32 - 2.0 * pad - gap) / 2.0;
    for (i, tile) in tiles.iter().enumerate() {
        let col = i % 2;
        let row = i / 2;
        let x = pad + col as f32 * (card_w + gap);
        let y = grid_top + row as f32 * (card_h + gap);
        let tile_accent = if style_id == 5 && i % 2 == 1 {
            Rgba::from_hex("#DFAE70", 1.0)
        } else if style_id == 6 && i % 2 == 1 {
            Rgba::from_hex("#62DCFF", 1.0)
        } else { accent };
        fill_rounded_rect(&mut pm, x, y, card_w, card_h, s(14.0), &Rgba::from_hex("#0B1C30", 0.92));
        stroke_rounded_rect(&mut pm, x, y, card_w, card_h, s(14.0), &Rgba::from_hex("#D7ECFF", 0.15), s(1.0));
        fill_rounded_rect(&mut pm, x, y + s(12.0), s(3.0), card_h - s(24.0), s(1.5), &tile_accent);
        fill_circle(&mut pm, x + s(26.0), y + card_h / 2.0, s(15.0), &tile_accent.a(0.16));
        draw_text_centered(&mut pm, &fonts, &format!("{:02}", i + 1), x + s(26.0), y + card_h / 2.0 + s(4.0), s(10.0), true, &tile_accent);
        draw_category_icon(&mut pm, menu_icon_slug(&tile.slug), x + s(58.0), y + card_h / 2.0, s(18.0));
        let pill = tile.usage.to_uppercase();
        let pill_w = (measure_text_mono(&fonts, &pill, s(8.0), true) + s(14.0)).min(s(78.0));
        let pill_x = x + card_w - pill_w - s(12.0);
        fill_rounded_rect(&mut pm, pill_x, y + s(12.0), pill_w, s(17.0), s(8.5), &tile_accent.a(0.15));
        draw_text_mono_centered(&mut pm, &fonts, &pill, pill_x + pill_w / 2.0, y + s(24.0), s(8.0), true, &tile_accent);
        let title_max = (pill_x - (x + s(77.0)) - s(8.0)).max(s(80.0));
        draw_text_max(&mut pm, &fonts, &tile.name.to_uppercase(), x + s(78.0), y + s(43.0), title_max, s(12.5), true, &Rgba::from_hex("#F3F7FC", 1.0));
        draw_text_max(&mut pm, &fonts, &tile.category, x + s(78.0), y + s(62.0), card_w - s(100.0), s(9.0), false, &Rgba::from_hex("#A5B8CE", 1.0));
        draw_chevron(&mut pm, x + card_w - s(10.0), y + card_h / 2.0, s(5.0), &tile_accent.a(0.9));
    }

    // Footer identity.
    fill_rounded_rect(&mut pm, pad, footer_y, w as f32 - 2.0 * pad, s(48.0), s(12.0), &Rgba::from_hex("#071629", 0.94));
    stroke_rounded_rect(&mut pm, pad, footer_y, w as f32 - 2.0 * pad, s(48.0), s(12.0), &Rgba::from_hex("#D7ECFF", 0.12), s(1.0));
    let requester = get_str(spec, "requesterName").unwrap_or("Người dùng");
    draw_avatar_flat(&mut pm, &fonts, pad + s(28.0), footer_y + s(24.0), s(32.0), requester, get_str(spec, "requesterAvatarPath"));
    draw_text(&mut pm, &fonts, requester, pad + s(54.0), footer_y + s(21.0), s(11.5), true, &Rgba::from_hex("#F4F8FF", 1.0));
    draw_text_mono(&mut pm, &fonts, &format!("{} MODULES AVAILABLE", tiles.len()), pad + s(54.0), footer_y + s(36.0), s(8.0), false, &Rgba::from_hex("#91A8C1", 1.0));
    let signature = format!("{}  /  {}  /  NEXUS", get_str(spec, "prefix").unwrap_or("/"), version_display(get_str(spec, "botVersion").unwrap_or("1.0.0")));
    draw_text_mono_right(&mut pm, &fonts, &signature, w as f32 - pad - s(14.0), footer_y + s(28.0), s(8.0), true, &accent);
    pm
}

fn render_menu_grid(spec: &Value) -> Pixmap {
    // NEXUS dùng bố cục Command Center riêng thay vì chỉ đổi màu accent.
    if spec.get("cardPack").and_then(|v| v.as_str()) == Some("nexus") {
        return render_menu_nexus(spec);
    }
    // TEMPLATE §1/§4: mặc định (không có menuStyle lưu sẵn) vẽ Flat
    // (style 7); nhóm đã chọn mẫu 2–6 qua /style vẫn vẽ theo mẫu đó
    // nhưng trên nền shell phẳng chung (menu_paint_bg).
    // "Aurora Flat" (menuStyle 7 / "flat": true): renderer riêng.
    // (Phải dùng flat_enabled, không chỉ sid == 7: "flat": true cũng
    // phải bật Flat cho menu như các họ card khác.)
    if crate::menu_style::flat_enabled(spec) || spec.get("menuStyle").is_none() {
        return render_menu_flat(spec);
    }
    let sid = crate::menu_style::menu_style_id(spec);
    if sid != 1 {
        return render_menu_styled(spec, sid);
    }
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    let opts = BgOptions {
        veil_alpha: [0.025, 0.04, 0.055],
        vignette_alpha: 0.055,
        aurora_strength: 0.22,
        ..Default::default()
    };
    paint_aurora_background_opts(&mut pm, w, h, &opts);

    let pad = s(24.0);
    let mut y = s(22.0);
    let text = pal.ink;
    let muted = pal.mute;

    // Header: icon bot + JOHNTRAN-RS / DANH SÁCH TÍNH NĂNG; đồng hồ phải.
    // "JOHNTRAN-RS" luôn accent #62dcff bold để nhấn mạnh brand
    // (user 2026-12-05 19:05); tên nhóm/tiêu đề dùng màu random theo seed.
    let icon_r = s(22.0);
    draw_bot_icon(&mut pm, &fonts, pad + icon_r, y + icon_r, icon_r);
    draw_text_shadowed(
        &mut pm,
        &fonts,
        "JOHNTRAN-RS",
        pad + s(54.0),
        y + s(15.0),
        s(22.0),
        true,
        &pal.accent,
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
        &tc.accent,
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
            &tc.accent,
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
    let version = version_display(get_str(spec, "botVersion").unwrap_or("1.0.0"));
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
        &tc.accent,
    );
    let _ = y;
    pm
}

// ---------------------------------------------------------------------------
// MENU "Aurora Flat" (menuStyle 7) — CÙNG hình học với render_menu_grid
// (header/footer, lưới 3 cột, thẻ 74px, pill số lệnh, chevron), chỉ đổi:
// nền phẳng #0a0f1a + khung hairline, tile phẳng + hairline, màu chữ cố
// định theo vai trò (không randomize_text), subtitle/đồng hồ/đếm/pill/
// footer mono (JetBrains Mono nhúng sẵn), icon bot + avatar phẳng.
// Số đếm lấy từ registry/spec như code gốc, không hardcode.
// ---------------------------------------------------------------------------
fn render_menu_flat(spec: &Value) -> Pixmap {
    use crate::menu_style::{FLAT_GREEN, FLAT_MUTE, FLAT_SURFACE2};
    let fonts = Fonts::load();
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    flat_bg(&mut pm, w, h);

    let pad = s(24.0);
    let mut y = s(22.0);
    // Màu chữ NGẪU NHIÊN theo seed (user 2026-12-05 19:05): tiêu đề/
    // tên nhóm/người gọi = primary, mô tả/phụ = secondary — mỗi lần
    // render ra bộ màu khác nhau trong bảng Aurora. Accent thương hiệu
    // #62dcff (số đếm, pill, PREFIX/version) và icon giữ nguyên.
    // Riêng "JOHNTRAN-RS" header luôn accent #62dcff bold để nhấn mạnh brand.
    let tc = random_text_colors(render_seed());
    let text = tc.primary;
    let muted = tc.secondary;
    let ink2 = tc.secondary;
    let accent = crate::menu_style::nexus_style_accent(spec);

    // Header: icon bot phẳng + JOHNTRAN-RS / DANH SÁCH TÍNH NĂNG; đồng hồ phải.
    let icon_r = s(22.0);
    flat_bot_icon(&mut pm, &fonts, pad + icon_r, y + icon_r, icon_r);
    draw_text(
        &mut pm,
        &fonts,
        "JOHNTRAN-RS",
        pad + s(54.0),
        y + s(15.0),
        s(22.0),
        true,
        &accent,
    );
    draw_text_mono(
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
    let cw = measure_text_mono(&fonts, &clock, s(13.0), false);
    draw_text_mono(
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

    // Dòng đếm: "N DANH MỤC" + "M LỆNH KHẢ DỤNG" (lấy từ spec như gốc).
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
    draw_text_mono(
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
    let aw = measure_text_mono(&fonts, &avail, s(10.0), true);
    draw_text_mono(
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
        flat_panel(&mut pm, x, gy, card_w, card_h, s(10.0));
        // Icon danh mục thật giữ nguyên (màu riêng từng nhóm là bản sắc).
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
            &ink2,
        );
        // Pill số lệnh: nền phẳng #16273f + mono đậm accent — gốc: nền
        // cyan 0.16 + chữ accent random.
        let pill = usage.to_string();
        let pw = measure_text_mono(&fonts, &pill, s(9.0), true) + s(12.0);
        let px = x + card_w - s(28.0) - pw;
        fill_rounded_rect(
            &mut pm,
            px,
            gy + s(14.0),
            pw,
            s(16.0),
            s(8.0),
            &Rgba::from_hex(FLAT_SURFACE2, 1.0),
        );
        draw_text_mono_centered(
            &mut pm,
            &fonts,
            &pill,
            px + pw / 2.0,
            gy + s(25.0),
            s(9.0),
            true,
            &accent,
        );
        draw_chevron(
            &mut pm,
            x + card_w - s(16.0),
            gy + card_h / 2.0,
            s(6.0),
            &Rgba::from_hex(FLAT_MUTE, 1.0),
        );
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

    // Footer: thanh phẳng + hairline — avatar + tên, số đếm, PREFIX, version.
    let fy = h as f32 - s(66.0);
    flat_panel(&mut pm, pad, fy, w as f32 - 2.0 * pad, s(46.0), s(12.0));
    let name = get_str(spec, "requesterName").unwrap_or("Người dùng");
    let avatar = get_str(spec, "requesterAvatarPath");
    draw_avatar_flat(&mut pm, &fonts, pad + s(30.0), fy + s(23.0), s(32.0), name, avatar);
    // Chấm presence xanh.
    fill_circle(
        &mut pm,
        pad + s(44.0),
        fy + s(38.0),
        s(4.0),
        &Rgba::from_hex(FLAT_GREEN, 1.0),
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
    draw_text_mono(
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
    let version = version_display(get_str(spec, "botVersion").unwrap_or("4.0.0"));
    let right = format!("PREFIX {prefix} · {version}");
    let rw = measure_text_mono(&fonts, &right, s(10.0), true);
    draw_text_mono(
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

// ---------------------------------------------------------------------------
// MENU STYLES 2–6 (/style) — lớp 2: renderer vẽ 10 thẻ danh mục theo token
// trong crate::menu_style. Style 1 (Aurora) giữ nguyên render_menu_grid.
// Khổ chung 750x527, cùng dữ liệu nhóm/lệnh, chỉ khác cách vẽ.
// ---------------------------------------------------------------------------

use crate::menu_style::{MenuBg, MenuHeader, MenuStyle};

/// 1 thẻ danh mục trong spec menu (name/usage/category/slug).
struct MenuTile {
    slug: String,
    name: String,
    usage: String,
    category: String,
}

/// Đọc 10 nhóm + tổng lệnh từ spec — cùng logic với render_menu_grid.
fn menu_tiles(spec: &Value) -> (Vec<MenuTile>, i64) {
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
    let tiles = groups
        .iter()
        .map(|g| {
            let slug = get_str(g, "slug").unwrap_or("info").to_string();
            let name = get_str(g, "name").unwrap_or("Info").to_string();
            let usage = get_str(g, "usage").unwrap_or("").to_string();
            let mut category = get_str(g, "category")
                .unwrap_or_else(|| menu_subtitle(&slug))
                .to_string();
            if category.is_empty() {
                category = menu_subtitle(&slug).to_string();
            }
            MenuTile {
                slug,
                name,
                usage,
                category,
            }
        })
        .collect();
    (tiles, total)
}

/// Màu nhấn của thẻ thứ idx — xoay vòng theo accent_cycle của style.
fn style_accent(st: &MenuStyle, idx: usize) -> Rgba {
    let n = st.accent_cycle.len().max(1);
    let hex = st.accent_cycle.get(idx % n).copied().unwrap_or("#62dcff");
    Rgba::from_hex(hex, 1.0)
}

// ---------------------------------------------------------------------------
// DỮ LIỆU LỆNH THẬT — chip tag trong thẻ danh mục (demo 1) + badge vai trò
// của folder (mẫu 3/4/5/6 hiện 10 MỤC TỔNG, không hiện lệnh riêng lẻ).
// Trích từ COMMAND_REGISTRY (crates/commands/src/admin.rs, đã audit khớp
// JS gốc) + nhóm menu theo menu_group_for_command; mô tả rút ngắn để vừa
// 1 dòng. Role: 0 = mọi người, 1 = support, 2 = admin bot. Khi registry
// đổi, cập nhật bảng này.
// ---------------------------------------------------------------------------

/// 1 lệnh trong bảng dữ liệu thật: tên (không prefix), mô tả ngắn, role.
/// `desc` hiện không có layout nào đọc (chip chỉ dùng tên, folder chỉ dùng
/// role) nhưng giữ lại làm tài liệu cho bảng lệnh thật.
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct MenuCmd {
    name: &'static str,
    desc: &'static str,
    role: u8,
}

/// Lệnh của 1 nhóm menu theo slug (sắp theo tên như collect_menu_groups).
/// BẢNG NÀY PHẢI KHỚP registry (`commands::admin::COMMAND_REGISTRY` +
/// `menu_group_for_command`): thêm/bớt/đổi nhóm lệnh thì sửa cả hai chỗ.
/// Thẻ menu chính dùng `menu_groups()` ở router, chi tiết thư mục dùng
/// `collect_menu_groups`; chip tag + badge role ở đây đọc bảng này.
fn menu_cmds_for(slug: &str) -> &'static [MenuCmd] {
    match slug {
        "info" => &[
            MenuCmd { name: "id", desc: "Lấy userId người dùng / ID nhóm", role: 0 },
            MenuCmd { name: "infofb", desc: "Thông tin người dùng Facebook", role: 0 },
        ],
        "public" => &[
            MenuCmd { name: "afk", desc: "Báo vắng mặt (chỉ admin bot); ai tag admin sẽ thấy thẻ AFK", role: 2 },
            MenuCmd { name: "card", desc: "Thẻ hồ sơ người dùng (layout Kenne400k)", role: 0 },
            MenuCmd { name: "getavt", desc: "Lấy ảnh đại diện người dùng", role: 0 },
            MenuCmd { name: "getlink", desc: "Lấy link từ tin nhắn reply", role: 0 },
            MenuCmd { name: "getvd", desc: "Gửi lại bản gốc video reply", role: 0 },
            MenuCmd { name: "getvoice", desc: "Trích audio từ video reply", role: 0 },
            MenuCmd { name: "mybank", desc: "Hiện mã QR ngân hàng để chuyển khoản", role: 0 },
            MenuCmd { name: "tiktok", desc: "Tải video/nhạc TikTok theo link", role: 0 },
        ],
        "music" => &[
            MenuCmd { name: "lyric", desc: "Xem lời bài hát", role: 0 },
            MenuCmd { name: "scl", desc: "Tìm và tải nhạc SoundCloud", role: 0 },
        ],
        "game" => &[
            MenuCmd { name: "caro", desc: "Cờ Caro 16x16: đấu AI hoặc PvP", role: 0 },
            MenuCmd { name: "noitu", desc: "Game nối từ theo lượt trong nhóm", role: 0 },
            MenuCmd { name: "sam", desc: "Sâm Lốc 2–4 người, 10 lá mỗi người", role: 0 },
            MenuCmd { name: "tlmn", desc: "Tiến Lên Miền Nam 2–4 người", role: 0 },
            MenuCmd { name: "tt", desc: "Phi Thăng Tiên Giới — tu tiên theo nhóm", role: 0 },
        ],
        "tools" => &[
            MenuCmd { name: "autodown", desc: "Tự động tải media từ link", role: 0 },
            MenuCmd { name: "autosend", desc: "Tự động gửi tin 1 tiếng/lần", role: 1 },
            MenuCmd { name: "checkapi", desc: "Kiểm tra sức khỏe các API ngoài mà bot dùng", role: 0 },
            MenuCmd { name: "get", desc: "Lấy khung Discord mới từ web Dis / tạo mã QR", role: 0 },
            MenuCmd { name: "stk", desc: "Tạo sticker từ 188 khung Discord", role: 0 },
            MenuCmd { name: "topchat", desc: "Top thành viên nhắn nhiều nhất", role: 0 },
        ],
        "anti" => &[
            MenuCmd { name: "anti", desc: "", role: 0 },
            MenuCmd { name: "anticard", desc: "", role: 0 },
            MenuCmd { name: "antidoodle", desc: "", role: 0 },
            MenuCmd { name: "antifile", desc: "", role: 0 },
            MenuCmd { name: "antigif", desc: "", role: 0 },
            MenuCmd { name: "antiinvite", desc: "", role: 0 },
            MenuCmd { name: "antijoin", desc: "", role: 0 },
            MenuCmd { name: "antilink", desc: "", role: 0 },
            MenuCmd { name: "antilocation", desc: "", role: 0 },
            MenuCmd { name: "antinude", desc: "", role: 0 },
            MenuCmd { name: "antiother", desc: "", role: 0 },
            MenuCmd { name: "antiphoto", desc: "", role: 0 },
            MenuCmd { name: "antiqr", desc: "", role: 0 },
            MenuCmd { name: "antireaction", desc: "", role: 0 },
            MenuCmd { name: "antirecall", desc: "", role: 0 },
            MenuCmd { name: "antisex", desc: "", role: 0 },
            MenuCmd { name: "antispam", desc: "", role: 0 },
            MenuCmd { name: "antistk", desc: "", role: 0 },
            MenuCmd { name: "antistklag", desc: "", role: 0 },
            MenuCmd { name: "antitaghide", desc: "", role: 0 },
            MenuCmd { name: "antivideo", desc: "", role: 0 },
            MenuCmd { name: "antivoice", desc: "", role: 0 },
            MenuCmd { name: "antiword", desc: "", role: 0 },
            MenuCmd { name: "autokick", desc: "", role: 1 },
        ],
        "manager" => &[
            MenuCmd { name: "adduser", desc: "Thêm người vào nhóm bằng ID/SĐT", role: 2 },
            MenuCmd { name: "delmsg", desc: "Xóa tin nhắn gần nhất trong nhóm", role: 0 },
            MenuCmd { name: "welcome", desc: "Quản lý lời chào thành viên mới", role: 2 },
        ],
        "admin" => &[
            MenuCmd { name: "adc", desc: "Áp dụng code hoặc tải code lên", role: 2 },
            MenuCmd { name: "admin", desc: "Quản lý admin và support của bot", role: 2 },
            MenuCmd { name: "reloadconfig", desc: "Tải lại config", role: 2 },
            MenuCmd { name: "restart", desc: "Khởi động lại bot", role: 2 },
            MenuCmd { name: "spam", desc: "Spam tin nhắn có tag người dùng", role: 2 },
            MenuCmd { name: "spamsticker", desc: "Spam sticker hiệu ứng màn hình", role: 2 },
            MenuCmd { name: "theme", desc: "Chọn ảnh nền Aurora cho Canvas", role: 2 },
            MenuCmd { name: "update", desc: "Lấy code mới từ GitHub và restart", role: 2 },
        ],
        "bot" => &[
            MenuCmd { name: "add", desc: "Thêm dữ liệu cho bot (từ cấm, theme, GIF...)", role: 2 },
            MenuCmd { name: "bot", desc: "Bật/tắt bot theo nhóm", role: 2 },
            MenuCmd { name: "command", desc: "Quản lý lệnh theo cấu trúc menu mới", role: 2 },
            MenuCmd { name: "events", desc: "Bật/tắt sự kiện tự động", role: 2 },
            MenuCmd { name: "jobs", desc: "Theo dõi queue và worker", role: 1 },
            MenuCmd { name: "prefix", desc: "Xem dấu lệnh (prefix) hiện tại của nhóm", role: 0 },
            MenuCmd { name: "setprefix", desc: "Đổi dấu lệnh (prefix) của nhóm (chỉ admin bot)", role: 2 },
            MenuCmd { name: "stats", desc: "Thống kê hoạt động bot và cache", role: 0 },
            MenuCmd { name: "status", desc: "Bảng trạng thái bot và thiết bị", role: 0 },
            MenuCmd { name: "style", desc: "Chọn mẫu hiển thị menu và mẫu thông báo theo nhóm", role: 2 },
        ],
        "hidden" => &[
            MenuCmd { name: "ask", desc: "Chat với AI (GPT + Gemini đua song song, model nhanh nhất trả lời)", role: 0 },
            MenuCmd { name: "gif", desc: "Tìm ảnh động GIF theo từ khóa, trả thẻ Canvas GIF động", role: 0 },
            MenuCmd { name: "girl", desc: "Xem ảnh ngẫu nhiên", role: 0 },
            MenuCmd { name: "hon", desc: "Hôn người bạn tag", role: 0 },
            MenuCmd { name: "meme", desc: "Xem ảnh meme ngẫu nhiên, trả thẻ Canvas", role: 0 },
            MenuCmd { name: "noi", desc: "Đọc văn bản thành giọng nói", role: 0 },
            MenuCmd { name: "pin", desc: "Tìm ảnh trên Pinterest theo từ khóa, trả thẻ Canvas", role: 0 },
            MenuCmd { name: "vdgirl", desc: "Xem video ngẫu nhiên", role: 0 },
        ],
        _ => &[],
    }
}

/// Vai trò hiển thị của 1 folder = vai trò của lệnh đầu nhóm (sắp theo
/// tên như collect_menu_groups): folder nào có lệnh đầu là QTV BOT thì
/// badge QTV BOT, còn lại USER/TRỢ LÝ. Dùng cho badge folder ở mẫu 3/4/5/6
/// (10 mục tổng, không hiện lệnh riêng lẻ).
fn folder_role(slug: &str) -> u8 {
    menu_cmds_for(slug).first().map(|c| c.role).unwrap_or(0)
}

/// Nhãn badge vai trò của lệnh (như demo: QTV / Admin / User).
fn role_label(role: u8) -> &'static str {
    match role {
        2 => "QTV BOT",
        1 => "TRỢ LÝ",
        _ => "USER",
    }
}

/// Vẽ pill badge vai trò, cạnh phải kết thúc tại `right_x`.
/// `fill` = nền đặc; `outline` = chỉ viền + chữ màu (nền trong suốt).
fn draw_role_badge(
    pm: &mut Pixmap,
    fonts: &Fonts,
    label: &str,
    right_x: f32,
    y: f32,
    h: f32,
    fill: Option<Rgba>,
    fg: Rgba,
    outline: Option<Rgba>,
) {
    let tw = measure_text(fonts, label, s(9.0), true);
    let pw = tw + s(14.0);
    let px = right_x - pw;
    if let Some(bg) = fill {
        fill_rounded_rect(pm, px, y, pw, h, h / 2.0, &bg);
    }
    if let Some(oc) = outline {
        stroke_rounded_rect(pm, px, y, pw, h, h / 2.0, &oc, s(1.0));
    }
    draw_text_centered(pm, fonts, label, px + pw / 2.0, y + h / 2.0 + s(3.5), s(9.0), true, &fg);
}

/// Vẽ pill badge vai trò, cạnh trái bắt đầu tại `x`.
fn draw_role_badge_left(
    pm: &mut Pixmap,
    fonts: &Fonts,
    label: &str,
    x: f32,
    y: f32,
    h: f32,
    fill: Option<Rgba>,
    fg: Rgba,
    outline: Option<Rgba>,
) {
    let tw = measure_text(fonts, label, s(9.0), true);
    let pw = tw + s(14.0);
    if let Some(bg) = fill {
        fill_rounded_rect(pm, x, y, pw, h, h / 2.0, &bg);
    }
    if let Some(oc) = outline {
        stroke_rounded_rect(pm, x, y, pw, h, h / 2.0, &oc, s(1.0));
    }
    draw_text_centered(pm, fonts, label, x + pw / 2.0, y + h / 2.0 + s(3.5), s(9.0), true, &fg);
}

/// Giờ + ngày HCM "HH:MM DD/MM/YYYY" (sidebar demo 5).
fn hcm_datetime() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 7 * 3600;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (h, m) = (tod / 3600, (tod / 60) % 60);
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{h:02}:{m:02} {d:02}/{mo:02}/{y}")
}

/// Vẽ nền theo mẫu.
/// Nền menu theo TEMPLATE §1: mọi mẫu menu (kể cả style 2–6 chọn
/// qua /style) nay vẽ trên cùng shell phẳng 2 lớp — nền #0a0f1a
/// (hoặc ảnh theme cover) + khung trong #101c2e inset 16.
/// `st` giữ trong signature cho call-site cũ; nền riêng từng mẫu
/// (glow/gradient/sao/pastel) không còn vẽ nữa.
fn menu_paint_bg(pm: &mut Pixmap, st: &MenuStyle, w: u32, h: u32) {
    let _ = st;
    paint_aurora_background(pm, w, h);
}

/// Sao xác định cũ (seed cố định → mẫu render ổn định). Giữ lại cho
/// tham chiếu; không còn gọi trên đường vẽ mới (TEMPLATE §10 cấm sao).
#[allow(dead_code)]
fn menu_stars(pm: &mut Pixmap, w: f32, h: f32, count: usize, seed: u32) {
    let mut x = if seed == 0 { 0x2545f491 } else { seed };
    for _ in 0..count {
        x ^= x.wrapping_shl(13);
        x ^= x.wrapping_shr(17);
        x ^= x.wrapping_shl(5);
        let sx = (x % (w as u32).max(1)) as f32;
        let sy = ((x >> 8) % (h as u32).max(1)) as f32;
        let r = 0.6 + ((x >> 16) % 10) as f32 / 10.0;
        let a = (0.25 + ((x >> 24) % 60) as f32 / 100.0).min(0.85);
        fill_circle(pm, sx, sy, r, &Rgba(255, 255, 255, a));
    }
}

/// Vẽ 1 pill header (nền tối, chữ màu), neo trái tại `x`; trả về x sau pill.
fn draw_header_pill(
    pm: &mut Pixmap,
    fonts: &Fonts,
    label: &str,
    x: f32,
    y: f32,
    fg: Rgba,
    bg: Rgba,
    outline: Option<Rgba>,
) -> f32 {
    let h = s(18.0);
    let pw = measure_text(fonts, label, s(9.5), true) + s(16.0);
    fill_rounded_rect(pm, x, y, pw, h, h / 2.0, &bg);
    if let Some(oc) = outline {
        stroke_rounded_rect(pm, x, y, pw, h, h / 2.0, &oc, s(1.0));
    }
    draw_text_centered(pm, fonts, label, x + pw / 2.0, y + h / 2.0 + s(3.5), s(9.5), true, &fg);
    x + pw + s(8.0)
}

/// Header lớn kiểu demo 2: "DANH SÁCH LỆNH" to + số lệnh vàng +
/// pill AURORA CORE / Prefix / vai trò / JOHNTRAN-RS + pill trang +
/// "HOẠT ĐỘNG" + dòng phụ. Đọc total/page/totalPages/prefix/role từ spec.
fn menu_header_big(
    pm: &mut Pixmap,
    fonts: &Fonts,
    spec: &Value,
    st: &MenuStyle,
    pad: f32,
    y: f32,
) -> f32 {
    let total = get_i64(spec, "totalCommands", 64);
    let folders = get_arr(spec, "commands").len();
    let prefix = get_str(spec, "prefix").unwrap_or("/");
    let role = match get_str(spec, "requesterRole").unwrap_or("user") {
        "owner" => "CHỦ NHÂN",
        "admin" => "QTV BOT",
        "support" => "TRỢ LÝ",
        _ => "USER",
    };
    draw_text(
        pm,
        fonts,
        "DANH SÁCH MỤC",
        pad,
        y + s(28.0),
        s(30.0),
        true,
        &st.ink,
    );
    let gold = Rgba::from_hex("#ffd166", 1.0);
    let big = format!("{folders}");
    let bw = measure_text(fonts, &big, s(30.0), true);
    let lw = measure_text(fonts, "MỤC", s(13.0), true);
    draw_text(
        pm,
        fonts,
        &big,
        750.0 - pad - bw - lw - s(6.0),
        y + s(28.0),
        s(30.0),
        true,
        &gold,
    );
    draw_text(
        pm,
        fonts,
        "MỤC",
        750.0 - pad - lw,
        y + s(28.0),
        s(13.0),
        true,
        &gold,
    );
    // Hàng pill: AURORA CORE / Prefix / vai trò / JOHNTRAN-RS.
    let pill_bg = Rgba::from_hex("#ffffff", 0.07);
    let pill_line = Rgba::from_hex("#ffffff", 0.10);
    let cyan = Rgba::from_hex("#62dcff", 1.0);
    let pill_fg = Rgba::from_hex("#dfeaff", 1.0);
    let mut px = pad;
    px = draw_header_pill(pm, fonts, "AURORA CORE", px, y + s(40.0), cyan, pill_bg, Some(pill_line));
    px = draw_header_pill(
        pm,
        fonts,
        &format!("Prefix: {prefix}"),
        px,
        y + s(40.0),
        pill_fg,
        pill_bg,
        Some(pill_line),
    );
    px = draw_header_pill(pm, fonts, role, px, y + s(40.0), pill_fg, pill_bg, Some(pill_line));
    draw_header_pill(pm, fonts, "JOHNTRAN-RS", px, y + s(40.0), cyan, pill_bg, Some(pill_line));
    // Phải: chỉ còn chấm xanh + HOẠT ĐỘNG. Chỉ có 1 /menu duy nhất —
    // không có "TRANG 01/06": 6 mẫu là 6 kiểu hiển thị của cùng 1 menu.
    let act = "● HOẠT ĐỘNG";
    let aw = measure_text(fonts, act, s(9.5), true);
    draw_text(
        pm,
        fonts,
        act,
        750.0 - pad - aw,
        y + s(52.5),
        s(9.5),
        true,
        &Rgba::from_hex("#3ddc97", 1.0),
    );
    // Dòng phụ như demo — nội dung là 10 mục tổng, không phải danh sách lệnh.
    let sub = format!("{folders} danh mục · {total} lệnh — nhập trực tiếp lệnh để dùng");
    draw_text(
        pm,
        fonts,
        &sub,
        pad,
        y + s(72.0),
        s(10.5),
        false,
        &st.mute,
    );
    y + s(84.0)
}

/// Tiêu đề mục kiểu demo 2: vạch dọc cyan + "DANH MỤC <TÊN>".
fn menu_section_title(
    pm: &mut Pixmap,
    fonts: &Fonts,
    title: &str,
    pad: f32,
    y: f32,
    color: &Rgba,
) -> f32 {
    fill_rounded_rect(
        pm,
        pad,
        y,
        s(4.0),
        s(16.0),
        s(2.0),
        &Rgba::from_hex("#62dcff", 1.0),
    );
    draw_text(
        pm,
        fonts,
        title,
        pad + s(12.0),
        y + s(13.0),
        s(12.0),
        true,
        color,
    );
    y + s(26.0)
}

/// Header "WELCOME" căn giữa kiểu demo 3.
/// Header WELCOME kiểu demo 3: chữ "WELCOME" khổng lồ góc trái, dưới là
/// "JOHNTRAN-RS" nhỏ. Demo 3 KHÔNG có
/// dòng phụ dưới tiêu đề và KHÔNG có thanh footer dưới cùng.
fn menu_header_welcome(
    pm: &mut Pixmap,
    fonts: &Fonts,
    _spec: &Value,
    st: &MenuStyle,
    pad: f32,
    y: f32,
) -> f32 {
    draw_text(
        pm,
        fonts,
        "WELCOME",
        pad,
        y + s(44.0),
        s(46.0),
        true,
        &st.ink,
    );
    // "JOHNTRAN-RS" nhỏ dưới WELCOME — luôn accent #62dcff để nhấn mạnh
    // brand (user 2026-12-05 19:05).
    draw_text(
        pm,
        fonts,
        "JOHNTRAN-RS",
        pad,
        y + s(62.0),
        s(11.0),
        true,
        &Rgba::from_hex(crate::menu_style::FLAT_ACCENT, 1.0),
    );
    y + s(74.0)
}

/// Header Pastel kiểu demo 4: tên người gọi lớn góc trái, dưới là
/// "JOHNTRAN-RS" nhỏ.
fn menu_header_pastel(
    pm: &mut Pixmap,
    fonts: &Fonts,
    spec: &Value,
    st: &MenuStyle,
    pad: f32,
    y: f32,
) -> f32 {
    let name = get_str(spec, "requesterName").unwrap_or("JOHNTRAN");
    draw_text(
        pm,
        fonts,
        name,
        pad,
        y + s(38.0),
        s(34.0),
        true,
        &st.ink,
    );
    // "JOHNTRAN-RS" nhỏ dưới tên người gọi — luôn accent #62dcff để
    // nhấn mạnh brand (user 2026-12-05 19:05).
    draw_text(
        pm,
        fonts,
        "JOHNTRAN-RS",
        pad,
        y + s(56.0),
        s(11.0),
        true,
        &Rgba::from_hex(crate::menu_style::FLAT_ACCENT, 1.0),
    );
    y + s(68.0)
}

/// Header kiểu demo 1 (Classic Modern Grid): "JOHNTRAN-RS" trái,
/// dòng "— BẢNG CHỌN 10 DANH MỤC CHỨC NĂNG —" giữa, "PREFIX / · v1.0.0" phải,
/// dải màu trên cùng như demo.
fn menu_header_demo1(
    pm: &mut Pixmap,
    fonts: &Fonts,
    st: &MenuStyle,
    pad: f32,
    y: f32,
) -> f32 {
    let mid = "— BẢNG CHỌN 10 DANH MỤC CHỨC NĂNG —";
    // Chỉ có 1 /menu duy nhất — không có "/menu [số]".
    let hint = "PREFIX / · v1.0.0";
    let hint_w = measure_text(fonts, hint, s(10.0), false);
    // "JOHNTRAN-RS" luôn accent #62dcff bold 13 để nhấn mạnh brand
    // (user 2026-12-05 19:05); dòng giữa dùng màu random theo seed.
    let brand = Rgba::from_hex(crate::menu_style::FLAT_ACCENT, 1.0);
    draw_text(pm, fonts, "JOHNTRAN-RS", pad, y + s(14.0), s(13.0), true, &brand);
    draw_text_centered(
        pm,
        fonts,
        mid,
        750.0 / 2.0,
        y + s(14.0),
        s(11.0),
        true,
        &st.ink,
    );
    draw_text(
        pm,
        fonts,
        hint,
        750.0 - pad - hint_w,
        y + s(14.0),
        s(10.0),
        false,
        &st.mute,
    );
    // Dải màu trên cùng của thẻ (như demo 1): 1 đường 3px.
    fill_rect(pm, pad, y + s(24.0), 750.0 - pad * 2.0, s(3.0), Rgba::from_hex("#7c6cff", 1.0));
    y + s(36.0)
}

/// Lưới 3 cột kiểu demo 1: thẻ danh mục có số, icon, tên, mô tả,
/// CHIP TAG lệnh (3 lệnh đầu của nhóm) và chân thẻ "menu: slug".
/// Chỉ có 1 /menu duy nhất — không có "menu 1/2/3" nên không ghi "hoặc: menu n".
fn menu_layout_classic(
    pm: &mut Pixmap,
    fonts: &Fonts,
    tiles: &[MenuTile],
    st: &MenuStyle,
    pad: f32,
    y: f32,
) {
    let cols = 3usize;
    let gap = st.gap;
    let card_w = (750.0 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let card_h = st.card_h;
    for (i, t) in tiles.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (card_w + gap);
        let gy = y + row as f32 * (card_h + gap);
        let ac = style_accent(st, i);
        fill_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile);
        stroke_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile_stroke, s(1.0));
        // Dải màu trên cùng của thẻ.
        fill_rounded_rect(pm, x, gy, card_w, s(3.0), s(1.5), &ac);
        // Số thứ tự + icon danh mục + pill số lệnh góc phải.
        let num = format!("{:02}", i + 1);
        draw_text(pm, fonts, &num, x + s(14.0), gy + s(22.0), s(13.0), true, &ac);
        draw_category_icon(
            pm,
            menu_icon_slug(&t.slug),
            x + s(46.0),
            gy + s(18.0),
            s(20.0),
        );
        let pill = t.usage.to_uppercase();
        let pw = measure_text(fonts, &pill, s(9.0), true) + s(12.0);
        let px = x + card_w - s(14.0) - pw;
        fill_rounded_rect(pm, px, gy + s(10.0), pw, s(16.0), s(8.0), &ac.a(0.16));
        draw_text_centered(pm, fonts, &pill, px + pw / 2.0, gy + s(21.0), s(9.0), true, &ac);
        // Tên + mô tả.
        draw_text(
            pm,
            fonts,
            &t.name.to_uppercase(),
            x + s(14.0),
            gy + s(44.0),
            s(13.0),
            true,
            &st.ink,
        );
        draw_text_max(
            pm,
            fonts,
            &t.category,
            x + s(14.0),
            gy + s(60.0),
            card_w - s(28.0),
            s(10.5),
            false,
            &st.mute,
        );
        // Chip tag: 3 lệnh đầu của nhóm (dữ liệu thật).
        let cmds = menu_cmds_for(&t.slug);
        let mut cx = x + s(14.0);
        let cy = gy + s(72.0);
        for cmd in cmds.iter().take(3) {
            let tw = measure_text(fonts, cmd.name, s(9.0), true);
            let cw2 = tw + s(12.0);
            if cx + cw2 > x + card_w - s(14.0) {
                break;
            }
            fill_rounded_rect(pm, cx, cy, cw2, s(16.0), s(8.0), &ac.a(0.14));
            draw_text_centered(pm, fonts, cmd.name, cx + cw2 / 2.0, cy + s(11.0), s(9.0), true, &ac);
            cx += cw2 + s(5.0);
        }
        // Chân thẻ như demo 1.
        draw_text(
            pm,
            fonts,
            &format!("menu: {}", t.slug),
            x + s(14.0),
            gy + card_h - s(6.0),
            s(8.5),
            false,
            &st.mute,
        );
    }
}

/// Màu badge vai trò (badge nền đặc): QTV BOT cam, TRỢ LÝ cyan, USER xanh lá.
fn badge_colors(role: u8) -> (Option<Rgba>, Rgba, Option<Rgba>) {
    match role {
        2 => (
            Some(Rgba::from_hex("#ff9f43", 1.0)),
            Rgba::from_hex("#1a1206", 1.0),
            None,
        ),
        1 => (
            Some(Rgba::from_hex("#62dcff", 1.0)),
            Rgba::from_hex("#06222c", 1.0),
            None,
        ),
        _ => (
            Some(Rgba::from_hex("#3ddc97", 1.0)),
            Rgba::from_hex("#062b1a", 1.0),
            None,
        ),
    }
}

/// TRANG DANH SÁCH MỤC kiểu demo 2: 2 cột × 5 hàng folder — icon danh mục,
/// tên folder + pill số lệnh, mô tả, số #01 vàng góc phải, badge vai trò
/// dưới phải. 10 folder nên hàng thấp hơn bản lệnh cũ (68 thay vì 108).
fn menu_layout_hud_folders(
    pm: &mut Pixmap,
    fonts: &Fonts,
    tiles: &[MenuTile],
    st: &MenuStyle,
    pad: f32,
    y: f32,
) {
    let cols = 2usize;
    let gap = st.gap;
    let card_w = (750.0 - 2.0 * pad - gap) / cols as f32;
    let card_h = st.card_h;
    for (i, t) in tiles.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (card_w + gap);
        let gy = y + row as f32 * (card_h + gap);
        let ac = style_accent(st, i);
        fill_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile);
        stroke_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile_stroke, s(1.0));
        // Icon danh mục (tự vẽ chip nền như demo 1).
        draw_category_icon(
            pm,
            menu_icon_slug(&t.slug),
            x + s(31.0),
            gy + s(31.0),
            s(34.0),
        );
        // Tên folder + pill số lệnh.
        let tx = x + s(60.0);
        let name = t.name.to_uppercase();
        draw_text(pm, fonts, &name, tx, gy + s(28.0), s(13.0), true, &st.ink);
        let pill = t.usage.to_uppercase();
        let nw = measure_text(fonts, &name, s(13.0), true);
        let pw = measure_text(fonts, &pill, s(9.0), true) + s(12.0);
        let px = tx + nw + s(8.0);
        fill_rounded_rect(pm, px, gy + s(17.0), pw, s(16.0), s(8.0), &ac.a(0.16));
        draw_text_centered(pm, fonts, &pill, px + pw / 2.0, gy + s(28.0), s(9.0), true, &ac);
        // Mô tả.
        draw_text_max(
            pm,
            fonts,
            &t.category,
            tx,
            gy + s(46.0),
            card_w - s(150.0),
            s(10.5),
            false,
            &st.mute,
        );
        // Số #01 vàng góc phải trên (như demo 2).
        let num = format!("#{:02}", i + 1);
        draw_text_right(
            pm,
            fonts,
            &num,
            x + card_w - s(14.0),
            gy + s(24.0),
            s(11.0),
            true,
            &Rgba::from_hex("#ffd166", 1.0),
        );
        // Badge vai trò dưới phải.
        let role = folder_role(&t.slug);
        let (fill, fg, outline) = badge_colors(role);
        draw_role_badge(
            pm,
            fonts,
            role_label(role),
            x + card_w - s(14.0),
            gy + card_h - s(28.0),
            s(18.0),
            fill,
            fg,
            outline,
        );
    }
}

/// Lưới 4 cột Ô FOLDER kiểu demo 3/4: tên folder + pill số lệnh, mô tả
/// 2 dòng, badge vai trò dưới trái. `shadow` = bóng mềm dưới thẻ (Pastel);
/// `badge_outline` = badge viền đỏ/xanh (Pastel) thay vì badge nền đặc
/// (Frosted). 10 folder → 3 hàng (4+4+2); demo không có số thứ tự góc phải.
fn menu_layout_folder_grid(
    pm: &mut Pixmap,
    fonts: &Fonts,
    tiles: &[MenuTile],
    st: &MenuStyle,
    pad: f32,
    y: f32,
    shadow: bool,
    badge_outline: bool,
) {
    let cols = 4usize;
    let gap = st.gap;
    let card_w = (750.0 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let card_h = st.card_h;
    for (i, t) in tiles.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (card_w + gap);
        let gy = y + row as f32 * (card_h + gap);
        let ac = style_accent(st, i);
        if shadow {
            fill_rounded_rect(
                pm,
                x,
                gy + s(3.0),
                card_w,
                card_h,
                st.radius,
                &Rgba::from_hex("#d9c9d9", 0.55),
            );
        }
        fill_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile);
        stroke_rounded_rect(pm, x, gy, card_w, card_h, st.radius, &st.tile_stroke, s(1.0));
        // Tên folder + pill số lệnh (demo không có số thứ tự góc phải).
        let name = t.name.to_uppercase();
        draw_text(
            pm,
            fonts,
            &name,
            x + s(12.0),
            gy + s(24.0),
            s(13.0),
            true,
            &st.ink,
        );
        let pill = t.usage.to_uppercase();
        let nw = measure_text(fonts, &name, s(13.0), true);
        let pw = measure_text(fonts, &pill, s(9.0), true) + s(12.0);
        let px = x + s(12.0) + nw + s(6.0);
        fill_rounded_rect(pm, px, gy + s(13.0), pw, s(16.0), s(8.0), &ac.a(0.16));
        draw_text_centered(pm, fonts, &pill, px + pw / 2.0, gy + s(24.0), s(9.0), true, &ac);
        // Mô tả 2 dòng.
        let lines = wrap_text_lines(fonts, &t.category, s(10.5), false, card_w - s(24.0));
        for (li, ln) in lines.iter().take(2).enumerate() {
            draw_text(
                pm,
                fonts,
                ln,
                x + s(12.0),
                gy + s(42.0) + li as f32 * s(14.0),
                s(10.5),
                false,
                &st.mute,
            );
        }
        // Badge vai trò dưới trái.
        let role = folder_role(&t.slug);
        let label = role_label(role);
        if badge_outline {
            let (fg, oc) = if role == 0 {
                (
                    Rgba::from_hex("#4a7ddb", 1.0),
                    Rgba::from_hex("#4a7ddb", 1.0),
                )
            } else {
                (
                    Rgba::from_hex("#e5484d", 1.0),
                    Rgba::from_hex("#e5484d", 1.0),
                )
            };
            draw_role_badge_left(
                pm,
                fonts,
                label,
                x + s(12.0),
                gy + card_h - s(28.0),
                s(18.0),
                None,
                fg,
                Some(oc),
            );
        } else {
            let (fill, fg, outline) = badge_colors(role);
            draw_role_badge_left(
                pm,
                fonts,
                label,
                x + s(12.0),
                gy + card_h - s(28.0),
                s(18.0),
                fill,
                fg,
                outline,
            );
        }
    }
}

/// Kiểu demo 5: sidebar trái (avatar + tên + UID + ngày giờ +
/// "DANH SÁCH LỆNH 64" + panel TRẠNG THÁI NHÓM) + danh sách
/// 10 folder thật bên phải (vạch nhấn trái + tên + pill số lệnh + mô tả
/// + #N + badge vai trò). Anti mặc định TẮT hết (cờ mặc định false) nên
/// 24 chấm đều đỏ; khi nhóm bật tính năng nào, chấm đó xanh.
/// Nhãn rút gọn cho panel anti mẫu 6: bỏ tiền tố "anti", viết hoa
/// ("antilink" → "LINK", "anti" → "ANTI", "autokick" → "AUTOKICK").
fn anti_short_label(name: &str) -> String {
    let short = name.strip_prefix("anti").unwrap_or(name);
    if short.is_empty() {
        "ANTI".to_string()
    } else {
        short.to_ascii_uppercase()
    }
}

fn menu_layout_starry(
    pm: &mut Pixmap,
    fonts: &Fonts,
    spec: &Value,
    tiles: &[MenuTile],
    total: i64,
    st: &MenuStyle,
) {
    let w = 750.0f32;
    let h = 527.0f32;
    let side_w = 208.0f32;
    let side_x = s(12.0);
    // Panel sidebar.
    fill_rounded_rect(
        pm,
        side_x,
        s(12.0),
        side_w,
        h - s(24.0),
        s(16.0),
        &Rgba::from_hex("#1a1033", 0.85),
    );
    stroke_rounded_rect(
        pm,
        side_x,
        s(12.0),
        side_w,
        h - s(24.0),
        s(16.0),
        &Rgba::from_hex("#b69cff", 0.25),
        s(1.0),
    );
    let cx = side_x + side_w / 2.0;
    // Thương hiệu + avatar + tên người gọi + UID + ngày giờ.
    draw_text_centered(
        pm,
        fonts,
        "JOHNTRAN-RS",
        cx,
        s(28.0),
        s(11.0),
        true,
        &style_accent(st, 2),
    );
    let name = get_str(spec, "requesterName").unwrap_or("Người dùng");
    let avatar = get_str(spec, "requesterAvatarPath");
    draw_avatar(pm, fonts, cx, s(70.0), s(64.0), name, avatar);
    draw_text_centered(pm, fonts, name, cx, s(124.0), s(14.0), true, &st.ink);
    let uid = get_str(spec, "requesterUid").unwrap_or("");
    if !uid.is_empty() {
        draw_text_centered(
            pm,
            fonts,
            &format!("UID {uid}"),
            cx,
            s(140.0),
            s(9.0),
            false,
            &st.mute,
        );
    }
    draw_text_centered(
        pm,
        fonts,
        &hcm_datetime(),
        cx,
        s(156.0),
        s(9.5),
        false,
        &st.mute,
    );
    hline(pm, side_x + s(16.0), side_x + side_w - s(16.0), s(170.0));
    // "DANH SÁCH LỆNH" + số lệnh lớn.
    draw_text_centered(
        pm,
        fonts,
        "DANH SÁCH LỆNH",
        cx,
        s(188.0),
        s(10.0),
        true,
        &st.ink,
    );
    draw_text_centered(
        pm,
        fonts,
        &format!("{total}"),
        cx,
        s(224.0),
        s(30.0),
        true,
        &style_accent(st, 2),
    );
    // Không ghi "1/6": chỉ có 1 /menu duy nhất, 6 mẫu là 6 kiểu hiển thị.
    hline(pm, side_x + s(16.0), side_x + side_w - s(16.0), s(256.0));
    // Panel TRẠNG THÁI NHÓM: đủ 24 lệnh ANTI thật, 2 cột × 12 hàng.
    draw_text(
        pm,
        fonts,
        "TRẠNG THÁI NHÓM",
        side_x + s(16.0),
        s(274.0),
        s(10.0),
        true,
        &st.ink,
    );
    let anti = menu_cmds_for("anti");
    let dot_on = Rgba::from_hex("#3ddc97", 1.0);
    let dot_off = Rgba::from_hex("#ff5c5c", 1.0);
    for (i, cmd) in anti.iter().enumerate() {
        let label = anti_short_label(cmd.name);
        let col = i % 2;
        let row = i / 2;
        let ax = side_x + s(16.0) + col as f32 * s(92.0);
        let ay = s(288.0) + row as f32 * s(16.0);
        // Mặc định tắt hết → chấm đỏ.
        fill_circle(pm, ax + s(4.0), ay + s(3.5), s(3.0), &dot_off);
        let _ = dot_on;
        draw_text(pm, fonts, &label, ax + s(12.0), ay + s(7.5), s(8.0), true, &st.mute);
    }
    // Version dưới sidebar.
    let version = version_display(get_str(spec, "botVersion").unwrap_or("1.0.0"));
    draw_text_centered(
        pm,
        fonts,
        &format!("PREFIX / · {version}"),
        cx,
        h - s(28.0),
        s(9.0),
        true,
        &style_accent(st, 2),
    );
    // Danh sách phải: tiêu đề + đồng hồ + 10 hàng folder thật.
    let lx = side_x + side_w + s(16.0);
    let lw = w - s(12.0) - lx;
    draw_text(
        pm,
        fonts,
        "DANH SÁCH MỤC",
        lx,
        s(38.0),
        s(13.0),
        true,
        &st.ink,
    );
    let clock = hcm_clock();
    let cw = measure_text(fonts, &clock, s(13.0), false);
    draw_text(
        pm,
        fonts,
        &clock,
        w - s(12.0) - cw,
        s(38.0),
        s(13.0),
        false,
        &st.ink,
    );
    let row_h = st.card_h;
    let y = s(50.0);
    for (i, t) in tiles.iter().enumerate() {
        let gy = y + i as f32 * (row_h + st.gap);
        let ac = style_accent(st, i);
        fill_rounded_rect(pm, lx, gy, lw, row_h, st.radius, &st.tile);
        stroke_rounded_rect(
            pm,
            lx,
            gy,
            lw,
            row_h,
            st.radius,
            &st.tile_stroke,
            s(1.0),
        );
        // Vạch nhấn trái.
        fill_rounded_rect(pm, lx, gy, s(4.0), row_h, s(2.0), &ac);
        let num = format!("#{}", i + 1);
        draw_text(
            pm,
            fonts,
            &num,
            lx + s(16.0),
            gy + s(26.0),
            s(12.0),
            true,
            &ac,
        );
        // Tên folder + pill số lệnh.
        let name = t.name.to_uppercase();
        let nx = lx + s(52.0);
        draw_text(pm, fonts, &name, nx, gy + s(20.0), s(12.0), true, &st.ink);
        let pill = t.usage.to_uppercase();
        let nw = measure_text(fonts, &name, s(12.0), true);
        let pw = measure_text(fonts, &pill, s(9.0), true) + s(12.0);
        let px = nx + nw + s(8.0);
        fill_rounded_rect(pm, px, gy + s(9.0), pw, s(15.0), s(7.5), &ac.a(0.16));
        draw_text_centered(pm, fonts, &pill, px + pw / 2.0, gy + s(20.0), s(9.0), true, &ac);
        draw_text_max(
            pm,
            fonts,
            &t.category,
            nx,
            gy + s(34.0),
            lw - s(150.0),
            s(9.5),
            false,
            &st.mute,
        );
        let role = folder_role(&t.slug);
        let (fill, fg, outline) = badge_colors(role);
        draw_role_badge(
            pm,
            fonts,
            role_label(role),
            lx + lw - s(12.0),
            gy + s(12.0),
            s(18.0),
            fill,
            fg,
            outline,
        );
    }
}

/// Điểm vào chung cho menu style 2–6 (style 1 đã xử lý ở render_menu_grid).
fn render_menu_styled(spec: &Value, sid: u8) -> Pixmap {
    let fonts = Fonts::load();
    let mut st = crate::menu_style::menu_style(sid);
    // Màu chữ NGẪU NHIÊN theo seed (user 2026-12-05 19:05): mọi style
    // nay vẽ trên nền phẳng tối nên đều dùng bộ 3 sáng random từ bảng
    // Aurora — kể cả style 4/5 vốn có nền sáng (nền sáng đã bỏ theo §1).
    // Accent thương hiệu #62dcff (pill/số đếm) giữ nguyên.
    let tc = random_text_colors(render_seed());
    st.ink = tc.primary;
    st.mute = tc.secondary;
    let w = WIDTH;
    let h = (w as f32 * 900.0 / 1280.0).round() as u32;
    let mut pm = new_pixmap(w, h);
    menu_paint_bg(&mut pm, &st, w, h);
    let (tiles, total) = menu_tiles(spec);
    let pad = s(24.0);
    match st.header {
        MenuHeader::Standard => {
            // Demo 1: lưới danh mục có chip tag + chân thẻ; demo không có
            // thanh footer dưới cùng nên không vẽ footer bar.
            let mut y = s(18.0);
            y = menu_header_demo1(&mut pm, &fonts, &st, pad, y);
            menu_layout_classic(&mut pm, &fonts, &tiles, &st, pad, y);
        }
        MenuHeader::BigTitle => {
            // Demo 2: TRANG DANH SÁCH MỤC — 10 dòng folder thật (không hiện
            // lệnh riêng lẻ); demo không có thanh footer dưới cùng.
            let mut y = s(18.0);
            y = menu_header_big(&mut pm, &fonts, spec, &st, pad, y);
            y = menu_section_title(&mut pm, &fonts, "10 DANH MỤC CHỨC NĂNG", pad, y, &st.ink);
            menu_layout_hud_folders(&mut pm, &fonts, &tiles, &st, pad, y);
            draw_text(
                &mut pm,
                &fonts,
                "Nhập /<tên lệnh> để dùng · /menu để xem tất cả danh mục",
                pad,
                h as f32 - s(12.0),
                s(10.0),
                false,
                &st.mute,
            );
        }
        MenuHeader::Welcome => {
            // Demo 3: WELCOME + lưới 4 cột 10 Ô FOLDER thật; demo không có
            // thanh footer dưới cùng.
            let mut y = s(16.0);
            y = menu_header_welcome(&mut pm, &fonts, spec, &st, pad, y);
            menu_layout_folder_grid(&mut pm, &fonts, &tiles, &st, pad, y, false, false);
        }
        MenuHeader::Light => {
            // Demo 4: tên người gọi + lưới 4 cột 10 Ô FOLDER thật; demo
            // không có thanh footer dưới cùng.
            let mut y = s(22.0);
            y = menu_header_pastel(&mut pm, &fonts, spec, &st, pad, y);
            menu_layout_folder_grid(&mut pm, &fonts, &tiles, &st, pad, y, true, true);
        }
        MenuHeader::Sidebar => {
            menu_layout_starry(&mut pm, &fonts, spec, &tiles, total, &st);
        }
    }
    pm
}

/// Thẻ thông báo (tb) của /style — 2 mẫu, tự thiết kế bằng code Canvas
/// thật (xem style-spec.md: tb do tôi tự thiết kế, không dùng ảnh AI).
/// Spec: `{ "type": "tb", "tbStyle": 1|2, "text": "...", "title": "...",
///         "requesterName": "JOHNTRAN" }`.
/// Thiết kế user chốt 2026-11-27 ~21:47: tb 1 = Thẻ RTF Hiện Đại (đổ
/// màu phong phú chuẩn RTF Zalo, tiêu đề in đậm viền màu nổi bật, thân
/// rõ ràng, chữ ký bot sang trọng, tự hủy 8s); tb 2 = Minimalist
/// Capsule Terminal (gọn tối đa, đúng 1 dòng).
/// Kính mờ (user 2026-11-27 ~21:42): nền thẻ BÁN TRONG SUỐT để thấy rõ
/// theme (ảnh nền Aurora) xuyên qua thẻ. Lưu ý: máy render không có
/// 6 ảnh theme JPG nên nền hiện là gradient dự phòng — trên máy user có
/// ảnh thật thì hiệu ứng mờ mới thấy rõ.
fn render_tb(spec: &Value) -> Pixmap {
    match crate::menu_style::tb_style_id(spec) {
        1 => render_tb_rtf(spec),
        _ => render_tb_capsule(spec),
    }
}

/// tb 1 — Thẻ RTF Hiện Đại: đổ màu phong phú chuẩn định dạng RTF Zalo
/// (user chốt 2026-11-27 ~21:47): tiêu đề in đậm viền màu nổi bật,
/// thân rõ ràng (✓ xanh + nội dung), chữ ký bot sang trọng, footer đếm
/// ngược tự hủy 8s. Ví dụ: "THÔNG BÁO HỆ THỐNG / ✓ Đã bật thành công
/// chế độ Anti-Link cho nhóm!".
fn render_tb_rtf(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = 320u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    let text = get_str(spec, "text").unwrap_or("Bạn không có quyền dùng lệnh này.");
    let title = get_str(spec, "title").unwrap_or("THÔNG BÁO");
    let name = get_str(spec, "requesterName").unwrap_or("JOHNTRAN");
    let accent = pal.accent;
    let green = pal.green;
    let gold = pal.gold;
    let ink = pal.ink;
    let mute = pal.mute;

    // Lớp 1 — thẻ ngoài kính mờ (bán trong suốt, nền Aurora xuyên qua).
    let cx0 = 28.0;
    let cy0 = 24.0;
    let cw = w as f32 - 56.0;
    let ch = 272.0;
    fill_rounded_rect(
        &mut pm,
        cx0,
        cy0,
        cw,
        ch,
        20.0,
        &Rgba::from_hex("#0d2036", 0.55),
    );
    stroke_rounded_rect(&mut pm, cx0, cy0, cw, ch, 20.0, &accent.a(0.40), 1.5);

    // Dải tiêu đề: viền màu nổi bật + icon "i" + tiêu đề in đậm.
    fill_rounded_rect(&mut pm, 44.0, 40.0, 662.0, 48.0, 12.0, &accent.a(0.14));
    stroke_rounded_rect(&mut pm, 44.0, 40.0, 662.0, 48.0, 12.0, &accent, 2.0);
    fill_circle(&mut pm, 76.0, 64.0, 14.0, &accent);
    draw_text_centered(&mut pm, &fonts, "i", 76.0, 70.0, 16.0, true, &Rgba(4, 16, 31, 1.0));
    draw_text(&mut pm, &fonts, title, 100.0, 71.0, 20.0, true, &accent);
    draw_text_right(&mut pm, &fonts, "JOHNTRAN-RS", 682.0, 71.0, 13.0, true, &mute);

    // Lớp 2 — thân thẻ: ✓ xanh + nội dung, vạch nhấn trái màu vàng.
    let px = 44.0;
    let py = 104.0;
    let pw = 662.0;
    let ph = 76.0;
    fill_rounded_rect(&mut pm, px, py, pw, ph, 12.0, &Rgba::from_hex("#ffffff", 0.07));
    stroke_rounded_rect(&mut pm, px, py, pw, ph, 12.0, &Rgba(255, 255, 255, 0.10), 1.2);
    fill_rounded_rect(&mut pm, px, py, 5.0, ph, 2.5, &gold);
    // Tách "✓" đầu câu để tô xanh, phần còn lại màu chữ thường.
    let (mark, rest) = match text.strip_prefix('✓') {
        Some(r) => ("✓", r.trim_start()),
        None => ("", text),
    };
    let mut tx = px + 24.0;
    let ty = py + ph / 2.0 + 7.0;
    if !mark.is_empty() {
        draw_text(&mut pm, &fonts, mark, tx, ty, 20.0, true, &green);
        tx += measure_text(&fonts, mark, 20.0, true) + 10.0;
    }
    let lines = wrap_text_lines(&fonts, rest, 19.0, false, px + pw - 24.0 - tx);
    let n = lines.len().max(1) as f32;
    let first = ty - (n - 1.0) * 13.0;
    for (i, line) in lines.iter().enumerate() {
        draw_text(
            &mut pm,
            &fonts,
            line,
            tx,
            first + i as f32 * 26.0,
            19.0,
            false,
            &ink,
        );
    }

    // Tag + chữ ký bot: avatar "J" + @Tên, JOHNTRAN (màu accent) ngay dưới.
    fill_circle(&mut pm, 62.0, 214.0, 18.0, &accent.a(0.22));
    stroke_circle(&mut pm, 62.0, 214.0, 18.0, &accent, 1.5);
    draw_text_centered(&mut pm, &fonts, "J", 62.0, 221.0, 18.0, true, &ink);
    draw_text(
        &mut pm,
        &fonts,
        &format!("@{name}"),
        90.0,
        214.0,
        19.0,
        true,
        &ink,
    );
    draw_text(&mut pm, &fonts, "JOHNTRAN", 90.0, 236.0, 14.0, true, &accent);
    hline(&mut pm, 56.0, 694.0, 254.0);

    // Footer: đếm ngược tự hủy + thanh tiến trình (đầy = còn đủ thời
    // gian lúc thẻ mới hiện; bot tự thu hồi sau đó — nối dây sau khi
    // chốt mẫu). Số giây đọc từ field "recallSecs" của spec (mặc định
    // 8 như tb 1 của /style); /tựhủy ghi số giây thật vào đây để
    // footer không ghi sai 8s khi thu hồi sau 5–300s.
    let recall_secs = spec.get("recallSecs").and_then(|v| v.as_u64()).unwrap_or(8);
    stroke_circle(&mut pm, 52.0, 272.0, 7.0, &mute, 1.5);
    draw_text(&mut pm, &fonts, &format!("Tự hủy sau {recall_secs} giây"), 66.0, 277.0, 14.0, false, &mute);
    draw_text_right(&mut pm, &fonts, &format!("{recall_secs}s"), 694.0, 277.0, 15.0, true, &accent);
    fill_rounded_rect(&mut pm, 44.0, 284.0, 662.0, 6.0, 3.0, &Rgba(255, 255, 255, 0.12));
    fill_rounded_rect(&mut pm, 44.0, 284.0, 662.0, 6.0, 3.0, &accent.a(0.90));
    pm
}

/// tb 2 — Minimalist Capsule Terminal: gọn tối đa, đúng 1 dòng
/// (user chốt 2026-11-27 ~21:47). Ví dụ:
/// "[ ✅ THÀNH CÔNG ] Đã bật chế độ Anti-Link."
/// Nhãn trạng thái trong [ ] tô xanh đậm, nội dung màu chữ thường.
/// Giữ tag @Tên + JOHNTRAN-RS như bản 21:43 (quy tắc chung của bot).
fn render_tb_capsule(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = 120u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);

    let text = get_str(spec, "text").unwrap_or("Bạn không có quyền dùng lệnh này.");
    let name = get_str(spec, "requesterName").unwrap_or("JOHNTRAN");
    let accent = pal.accent;
    let green = pal.green;
    let ink = pal.ink;
    let mute = pal.mute;

    // Viên nang kính mờ (bán trong suốt, nền Aurora xuyên qua).
    fill_rounded_rect(&mut pm, 28.0, 36.0, 694.0, 48.0, 24.0, &accent.a(0.16));
    stroke_rounded_rect(&mut pm, 28.0, 36.0, 694.0, 48.0, 24.0, &accent.a(0.70), 1.5);

    // 1 dòng duy nhất: tag @Tên + "[ ... ]" xanh đậm + nội dung +
    // JOHNTRAN-RS cuối phải.
    let mut tx = 52.0;
    let tag = format!("@{name}");
    draw_text(&mut pm, &fonts, &tag, tx, 66.0, 17.0, true, &accent);
    tx += measure_text(&fonts, &tag, 17.0, true) + 12.0;
    let (label, rest) = match text.find(']') {
        Some(end) if text.starts_with('[') => (&text[..=end], text[end + 1..].trim_start()),
        _ => ("", text),
    };
    if !label.is_empty() {
        draw_text(&mut pm, &fonts, label, tx, 66.0, 17.0, true, &green);
        tx += measure_text(&fonts, label, 17.0, true) + 10.0;
    }
    draw_text_max(
        &mut pm,
        &fonts,
        rest,
        tx,
        66.0,
        694.0 - tx - 96.0,
        17.0,
        false,
        &ink,
    );
    draw_text_right(&mut pm, &fonts, "JOHNTRAN-RS", 694.0, 64.0, 12.0, true, &mute);
    pm
}

/// Mũi tên chevron ">" — JS vẽ 2 đoạn thẳng.
fn draw_chevron(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: &Rgba) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r * 0.5, cy - r);
    pb.line_to(cx + r * 0.5, cy);
    pb.line_to(cx - r * 0.5, cy + r);
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, *color, s(1.6));
    }
}

/// Thẻ folder: 1 danh mục — thiết kế glass card Aurora theo mẫu /game, /bot, /info...
/// Spec: { title, subtitle, slug?, requesterName?, requesterAvatarPath?, count?, botVersion?, footer? }.
fn render_folder_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = s(260.0) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background_opts(
        &mut pm,
        w,
        h,
        &BgOptions {
            veil_alpha: [0.025, 0.04, 0.055],
            vignette_alpha: 0.055,
            aurora_strength: 0.22,
            ..Default::default()
        },
    );

    let pad = s(22.0);
    let card_x = pad;
    let card_y = pad;
    let card_w = w as f32 - 2.0 * pad;
    let card_h = h as f32 - 2.0 * pad;
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;

    // Glass panel chính
    fill_rounded_rect(
        &mut pm,
        card_x,
        card_y,
        card_w,
        card_h,
        s(18.0),
        &Rgba::from_hex("#0a1b30", 0.58),
    );
    stroke_rounded_rect(
        &mut pm,
        card_x,
        card_y,
        card_w,
        card_h,
        s(18.0),
        &accent.a(0.32),
        s(1.2),
    );

    let inner_x = card_x + s(24.0);
    let slug = get_str(spec, "slug").unwrap_or("folder");
    let raw_title = get_str(spec, "title").unwrap_or("Danh mục");
    let heading = if raw_title.to_lowercase().starts_with("chi tiết") {
        raw_title.to_string()
    } else {
        format!("Chi tiết chức năng: {raw_title}")
    };
    let subtitle = get_str(spec, "subtitle").unwrap_or("Danh sách lệnh khả dụng");

    // Icon danh mục + Tiêu đề
    let icon_cx = inner_x + s(18.0);
    let icon_cy = card_y + s(38.0);
    fill_rounded_rect(
        &mut pm,
        inner_x,
        card_y + s(20.0),
        s(36.0),
        s(36.0),
        s(10.0),
        &accent.a(0.14),
    );
    crate::menu_icons::draw_category_icon(&mut pm, slug, icon_cx, icon_cy, s(22.0));

    let title_max_w = card_w - s(165.0);
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "sans-bold",
        &heading,
        inner_x + s(48.0),
        card_y + s(44.0),
        19.0,
        text,
        "left",
        title_max_w,
    );

    // Phụ đề
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "sans",
        subtitle,
        inner_x,
        card_y + s(84.0),
        13.0,
        muted,
        "left",
        card_w - s(125.0),
    );

    // Avatar người gọi bên phải + chấm online xanh
    let req_name = get_str(spec, "requesterName").unwrap_or("Người dùng");
    let avatar_path = get_str(spec, "requesterAvatarPath");
    let av_size = s(68.0);
    let av_cx = card_x + card_w - s(56.0);
    let av_cy = card_y + s(78.0);
    draw_avatar(&mut pm, &fonts, av_cx, av_cy, av_size, req_name, avatar_path);
    fill_circle(
        &mut pm,
        av_cx + av_size * 0.34,
        av_cy + av_size * 0.34,
        s(6.5),
        &Rgba::from_hex("#0a1b30", 1.0),
    );
    fill_circle(
        &mut pm,
        av_cx + av_size * 0.34,
        av_cy + av_size * 0.34,
        s(4.8),
        &Rgba::from_hex("#3ddc97", 1.0),
    );

    // Pill hướng dẫn
    let pill_y = card_y + s(112.0);
    let pill_w = card_w - s(132.0);
    let pill_h = s(36.0);
    fill_rounded_rect(
        &mut pm,
        inner_x,
        pill_y,
        pill_w,
        pill_h,
        s(10.0),
        &Rgba::from_hex("#102744", 0.78),
    );
    stroke_rounded_rect(
        &mut pm,
        inner_x,
        pill_y,
        pill_w,
        pill_h,
        s(10.0),
        &accent.a(0.24),
        s(1.0),
    );
    let badge_x = inner_x + s(18.0);
    let badge_y = pill_y + pill_h / 2.0;
    let pink = Rgba::from_hex("#ff6aa2", 1.0);
    fill_circle(&mut pm, badge_x, badge_y, s(8.0), &pink.a(0.18));
    draw_text(
        &mut pm,
        &fonts,
        "i",
        badge_x - s(2.0),
        badge_y + s(4.0),
        s(11.0),
        true,
        &pink,
    );
    let hint = format!("Gõ tên lệnh hoặc tag bot để thực thi chức năng {raw_title}");
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "sans",
        &hint,
        inner_x + s(34.0),
        pill_y + s(22.0),
        11.0,
        text.a(0.9),
        "left",
        pill_w - s(46.0),
    );

    // Footer trong glass card
    let cmds_len = get_arr(spec, "commands").len();
    let count = get_i64(spec, "count", cmds_len as i64);
    let left_footer = format!("{count} LỆNH KHẢ DỤNG");
    draw_text(
        &mut pm,
        &fonts,
        &left_footer,
        inner_x,
        card_y + card_h - s(20.0),
        s(10.0),
        true,
        &tc.accent,
    );
    let version = get_str(spec, "botVersion").unwrap_or("1.0.0");
    let right_footer = get_str(spec, "footer")
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("JOHNTRAN-RS · v{version}"));
    let rw = measure_text(&fonts, &right_footer, s(10.0), false);
    draw_text(
        &mut pm,
        &fonts,
        &right_footer,
        card_x + card_w - s(22.0) - rw,
        card_y + card_h - s(20.0),
        s(10.0),
        false,
        &muted,
    );
    pm
}

// ---------------------------------------------------------------------------
// ANTI-PANEL — thẻ "Bảo vệ nhóm (Anti-Protection)" cho lệnh /anti trần.
// Thiết kế theo ảnh mẫu user gửi: header bo tròn (icon Anti + tiêu đề +
// phụ đề + avatar người gọi + chấm online xanh), lưới 2 cột các dòng
// toggle (icon vuông màu + tên + tag nhỏ bên dưới + công tắc gạt phải),
// chân thẻ "N/21 ĐANG BẬT" + 1.0.2 (như ảnh mẫu + panel). Nền gradient mờ Aurora như các thẻ
// khác (không lấy nền trắng của ảnh mẫu — ảnh mẫu là app khác).
// Spec: { type: "anti-panel", requesterName?, requesterAvatarPath?,
//         botVersion?, enabledCount?, botRoleNotice?, items: [{ label, tag,
//         icon, tone, enabled }] } — items theo đúng thứ tự
//         anti::MENU_ITEMS, trạng thái enabled là cờ thật của nhóm (router
//         đọc ThreadData). botRoleNotice là dòng ghi chú QTV của bot
//         (anti::bot_role_notice): có thì vẽ thêm 1 dải ghi chú giữa header
//         và lưới toggle, không có (spec cũ) thì thẻ giữ nguyên kích thước.
// ---------------------------------------------------------------------------

/// Màu công tắc BẬT (xanh dương như ảnh mẫu) / TẮT (xám).
const ANTI_TOGGLE_ON: &str = "#1f9cf0";
const ANTI_TOGGLE_OFF: &str = "#c3cad4";

/// Vẽ 1 công tắc gạt: rãnh bo tròn + núm trắng (trái = TẮT, phải = BẬT).
fn draw_toggle(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, enabled: bool) {
    let track = if enabled {
        Rgba::from_hex(ANTI_TOGGLE_ON, 1.0)
    } else {
        Rgba::from_hex(ANTI_TOGGLE_OFF, 0.9)
    };
    fill_rounded_rect(pm, x, y, w, h, h / 2.0, &track);
    let knob_r = h / 2.0 - 3.0;
    let knob_cx = if enabled { x + w - h / 2.0 } else { x + h / 2.0 };
    fill_circle(
        pm,
        knob_cx,
        y + h / 2.0,
        knob_r,
        &Rgba::from_hex("#ffffff", 1.0),
    );
}

fn render_anti_panel(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let _tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;

    let items = get_arr(spec, "items");
    let rows = (items.len() + 1) / 2;

    let pad = s(24.0);
    let header_h = s(116.0);
    let row_h = s(62.0);
    let row_gap = s(10.0);
    let gap = s(16.0);
    let footer_h = s(34.0);
    // Dải ghi chú QTV của bot (anti::bot_role_notice): chỉ khi spec có
    // botRoleNotice khác rỗng; spec cũ không có field thì thẻ giữ nguyên
    // kích thước cũ (test cũ 1006/358 không đổi).
    let notice = get_str(spec, "botRoleNotice").unwrap_or("");
    let notice_h = if notice.is_empty() { 0.0 } else { s(44.0) };
    let notice_gap = if notice.is_empty() { 0.0 } else { gap };
    let h = (pad
        + header_h
        + gap
        + notice_h
        + notice_gap
        + rows as f32 * row_h
        + rows.saturating_sub(1) as f32 * row_gap
        + gap
        + footer_h
        + s(18.0)) as u32;

    let mut pm = new_pixmap(w, h);
    paint_aurora_background_opts(
        &mut pm,
        w,
        h,
        &BgOptions {
            veil_alpha: [0.025, 0.04, 0.055],
            vignette_alpha: 0.055,
            aurora_strength: 0.22,
            ..Default::default()
        },
    );

    // Header: thẻ kính mờ bo tròn.
    let card_x = pad;
    let card_y = pad;
    let card_w = w as f32 - 2.0 * pad;
    fill_rounded_rect(
        &mut pm,
        card_x,
        card_y,
        card_w,
        header_h,
        s(18.0),
        &Rgba::from_hex("#0a1b30", 0.58),
    );
    stroke_rounded_rect(
        &mut pm,
        card_x,
        card_y,
        card_w,
        header_h,
        s(18.0),
        &accent.a(0.32),
        s(1.2),
    );

    // Icon danh mục Anti (khiên) trong chip vuông.
    let chip = s(76.0);
    let chip_x = card_x + s(20.0);
    let chip_y = card_y + (header_h - chip) / 2.0;
    fill_rounded_rect(
        &mut pm,
        chip_x,
        chip_y,
        chip,
        chip,
        s(16.0),
        &accent.a(0.14),
    );
    draw_category_icon(
        &mut pm,
        "anti",
        chip_x + chip / 2.0,
        chip_y + chip / 2.0,
        s(44.0),
    );

    // Tiêu đề + phụ đề.
    let tx = chip_x + chip + s(16.0);
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "sans-bold",
        "Bảo vệ nhóm (Anti-Protection)",
        tx,
        card_y + s(52.0),
        24.0,
        text,
        "left",
        card_w - chip - s(140.0),
    );
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "sans",
        "Bảo vệ nhóm",
        tx,
        card_y + s(84.0),
        15.0,
        muted,
        "left",
        card_w - chip - s(140.0),
    );

    // Avatar người gọi + chấm online xanh (như thẻ folder).
    let req_name = get_str(spec, "requesterName").unwrap_or("Người dùng");
    let avatar_path = get_str(spec, "requesterAvatarPath");
    let av_size = s(72.0);
    let av_cx = card_x + card_w - s(58.0);
    let av_cy = card_y + header_h / 2.0;
    draw_avatar(&mut pm, &fonts, av_cx, av_cy, av_size, req_name, avatar_path);
    fill_circle(
        &mut pm,
        av_cx + av_size * 0.34,
        av_cy + av_size * 0.34,
        s(6.5),
        &Rgba::from_hex("#0a1b30", 1.0),
    );
    fill_circle(
        &mut pm,
        av_cx + av_size * 0.34,
        av_cy + av_size * 0.34,
        s(4.8),
        &Rgba::from_hex("#3ddc97", 1.0),
    );

    // Dải ghi chú QTV của bot (giữa header và lưới toggle).
    if !notice.is_empty() {
        // Emoji đầu dòng (⛔/⚠️/✅) không có trong font hệ thống nên vẽ
        // chấm màu thay cho emoji, còn lại vẽ chữ.
        let (dot, notice_text) = if let Some(t) = notice.strip_prefix("⛔ ") {
            ("#ff6a6a", t)
        } else if let Some(t) = notice
            .strip_prefix("⚠️ ")
            .or_else(|| notice.strip_prefix("⚠ "))
        {
            ("#f5b83d", t)
        } else if let Some(t) = notice.strip_prefix("✅ ") {
            ("#3ddc97", t)
        } else {
            ("#62dcff", notice)
        };
        let strip_y = card_y + header_h + gap;
        fill_rounded_rect(
            &mut pm,
            card_x,
            strip_y,
            card_w,
            notice_h,
            s(12.0),
            &Rgba::from_hex("#102744", 0.78),
        );
        stroke_rounded_rect(
            &mut pm,
            card_x,
            strip_y,
            card_w,
            notice_h,
            s(12.0),
            &accent.a(0.24),
            s(1.0),
        );
        fill_circle(
            &mut pm,
            card_x + s(22.0),
            strip_y + notice_h / 2.0,
            s(6.0),
            &Rgba::from_hex(dot, 1.0),
        );
        crate::theme::draw_text_fit(
            &mut pm,
            &fonts,
            "sans-bold",
            notice_text,
            card_x + s(38.0),
            strip_y + notice_h / 2.0 + s(4.5),
            13.0,
            text,
            "left",
            card_w - s(56.0),
        );
    }

    // Lưới 2 cột các dòng toggle.
    let cols = 2usize;
    let col_gap = s(12.0);
    let row_w = (w as f32 - 2.0 * pad - col_gap) / cols as f32;
    let grid_y = card_y + header_h + gap + notice_h + notice_gap;
    for (i, item) in items.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (row_w + col_gap);
        let ry = grid_y + row as f32 * (row_h + row_gap);
        let label = get_str(item, "label").unwrap_or("");
        let tag = get_str(item, "tag").unwrap_or("");
        let icon = get_str(item, "icon").unwrap_or("?");
        let tone = Rgba::from_hex(get_str(item, "tone").unwrap_or("#62dcff"), 1.0);
        let enabled = item
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        // Thẻ dòng: kính mờ như tile menu.
        let tile = Rgba::from_hex("#0c2038", 0.72);
        fill_rounded_rect(&mut pm, x, ry, row_w, row_h, s(12.0), &tile);
        stroke_rounded_rect(
            &mut pm,
            x,
            ry,
            row_w,
            row_h,
            s(12.0),
            &Rgba::from_hex("#62dcff", 0.20),
            s(1.0),
        );

        // Icon vuông màu + glyph trắng.
        let icon_size = s(44.0);
        let ix = x + s(12.0);
        let iy = ry + (row_h - icon_size) / 2.0;
        fill_rounded_rect(&mut pm, ix, iy, icon_size, icon_size, s(10.0), &tone);
        let glyph_len = icon.chars().count();
        let glyph_size = if glyph_len <= 2 {
            16.0
        } else if glyph_len == 3 {
            13.0
        } else {
            11.0
        };
        draw_text_centered(
            &mut pm,
            &fonts,
            icon,
            ix + icon_size / 2.0,
            iy + icon_size / 2.0 + glyph_size * 0.35,
            glyph_size,
            true,
            &Rgba::from_hex("#ffffff", 1.0),
        );

        // Tên + tag nhỏ bên dưới.
        let tx2 = ix + icon_size + s(10.0);
        let text_max = row_w - (tx2 - x) - s(76.0);
        draw_text_max(
            &mut pm,
            &fonts,
            label,
            tx2,
            ry + s(27.0),
            text_max,
            16.0,
            true,
            &text,
        );
        draw_text_max(
            &mut pm,
            &fonts,
            tag,
            tx2,
            ry + s(47.0),
            text_max,
            12.0,
            false,
            &muted,
        );

        // Công tắc gạt bên phải.
        let tog_w = s(52.0);
        let tog_h = s(28.0);
        draw_toggle(
            &mut pm,
            x + row_w - s(12.0) - tog_w,
            ry + (row_h - tog_h) / 2.0,
            tog_w,
            tog_h,
            enabled,
        );
    }

    // Chân thẻ: số đang BẬT bên trái, version bên phải.
    let fy = grid_y
        + rows as f32 * row_h
        + rows.saturating_sub(1) as f32 * row_gap
        + gap;
    let enabled_count = get_i64(spec, "enabledCount", -1);
    let on_count = if enabled_count >= 0 {
        enabled_count
    } else {
        items
            .iter()
            .filter(|it| it.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false))
            .count() as i64
    };
    let left_footer = format!("{on_count}/{} ĐANG BẬT", items.len());
    draw_text(
        &mut pm,
        &fonts,
        &left_footer,
        pad,
        fy + s(22.0),
        s(13.0),
        true,
        &accent,
    );
    let version = get_str(spec, "botVersion").unwrap_or("1.0.2");
    let right_footer = format!("{version}");
    let rw = measure_text(&fonts, &right_footer, s(13.0), false);
    draw_text(
        &mut pm,
        &fonts,
        &right_footer,
        w as f32 - pad - rw,
        fy + s(22.0),
        s(13.0),
        false,
        &muted,
    );
    pm
}

// ---------------------------------------------------------------------------
// VIP + CARD — core/canvas/vip.js (renderVipCard) và index.js (renderCard)
// ---------------------------------------------------------------------------

/// Emoji fallback của vip.js: từ/emoji → chữ thay thế.
fn vip_emoji_fallback(word: &str) -> Option<&'static str> {
    Some(match word {
        "✓" | "✅" | "✔" | "check" | "success" | "done" | "ok" => "OK",
        "❌" | "✖" | "✗" | "error" | "fail" | "failed" => "X",
        "⚠" | "⚠️" | "!" | "alert" | "warning" | "warn" => "!",
        "ℹ" | "ℹ️" | "i" | "info" => "i",
        "⭐" | "★" => "*",
        "🔥" => "!",
        "💎" => "◆",
        "🎵" | "♪" | "♫" => "♪",
        "👑" => "#",
        "❤" | "❤️" | "♥" => "♥",
        _ => return None,
    })
}

/// Vẽ 1 từ: nếu là emoji/từ đặc biệt thì vẽ fallback, không thì vẽ thường.
fn draw_vip_word(
    pm: &mut Pixmap,
    fonts: &Fonts,
    word: &str,
    x: f32,
    baseline: f32,
    size: f32,
    bold: bool,
    color: &Rgba,
) -> f32 {
    let text = vip_emoji_fallback(word).unwrap_or(word);
    draw_text(pm, fonts, text, x, baseline, size, bold, color);
    measure_text(fonts, text, size, bold)
}

/// Thẻ VIP — JS renderVipCard.
/// Spec: { theme: "Tên theme", subtitle?, rows: [{ icon?, label, lines: [..] }],
///         footer? }.
fn render_vip_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let rows = get_arr(spec, "rows");
    let subtitle = get_str(spec, "subtitle").unwrap_or("");
    let mut row_hs: Vec<f32> = Vec::new();
    let mut total_h = s(116.0);
    if !subtitle.is_empty() {
        total_h += s(42.0);
    }
    for r in rows {
        let lines = get_arr(r, "lines");
        let n = lines.len().max(1) as f32;
        let rh = s(42.0 + n * 24.0) + s(12.0);
        row_hs.push(rh);
        total_h += rh;
    }
    total_h += s(52.0);
    let h = (total_h.max(s(230.0)) as u32).max(1);
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;

    // Thanh accent trái.
    fill_rect(
        &mut pm,
        0.0,
        0.0,
        s(7.0),
        h as f32,
        Rgba::from_hex("#62dcff", 1.0),
    );
    let mut y = s(28.0);
    // Icon box + label + tiêu đề.
    fill_rounded_rect(
        &mut pm,
        s(28.0),
        y,
        s(55.0),
        s(55.0),
        s(12.0),
        &Rgba::from_hex("#62dcff", 0.13),
    );
    stroke_rounded_rect(
        &mut pm,
        s(28.0),
        y,
        s(55.0),
        s(55.0),
        s(12.0),
        &Rgba::from_hex("#62dcff", 0.45),
        s(1.0),
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        "◆",
        s(28.0) + s(27.5),
        y + s(36.0),
        s(24.0),
        true,
        &tc.accent,
    );
    let theme_name = get_str(spec, "theme").unwrap_or("Aurora Cyber");
    draw_text(
        &mut pm,
        &fonts,
        &format!("JOHNTRAN / {}", theme_name.to_uppercase()),
        s(98.0),
        y + s(16.0),
        s(9.0),
        true,
        &tc.accent,
    );
    let title = get_str(spec, "title").unwrap_or("VIP");
    draw_text_shadowed(
        &mut pm,
        &fonts,
        title,
        s(98.0),
        y + s(46.0),
        s(28.0),
        true,
        &text,
    );
    y += s(88.0);
    if !subtitle.is_empty() {
        let lines = wrap_text_lines(&fonts, subtitle, s(13.0), false, w as f32 - s(56.0));
        for ln in lines {
            draw_text(&mut pm, &fonts, &ln, s(28.0), y + s(14.0), s(13.0), false, &muted);
            y += s(22.0);
        }
        y += s(20.0);
    }
    // Các hàng.
    for (i, r) in rows.iter().enumerate() {
        let rh = row_hs[i];
        panel_aurora(&mut pm, s(28.0), y, w as f32 - s(56.0), rh, s(12.0), None);
        let icon = get_str(r, "icon").unwrap_or("•");
        draw_text_centered(
            &mut pm,
            &fonts,
            icon,
            s(28.0) + s(28.0),
            y + s(28.0),
            s(16.0),
            true,
            &tc.accent,
        );
        let label_txt = get_str(r, "label").unwrap_or("");
        draw_text(
            &mut pm,
            &fonts,
            &label_spaced(&label_txt.to_uppercase()),
            s(28.0) + s(52.0),
            y + s(18.0),
            s(8.0),
            true,
            &tc.accent,
        );
        let mut ly = y + s(38.0);
        for ln in get_arr(r, "lines") {
            let s_line = ln.as_str().unwrap_or("");
            // Vẽ từng từ để emoji được thay bằng fallback.
            let mut lx = s(28.0) + s(52.0);
            for word in s_line.split_whitespace() {
                let adv = draw_vip_word(&mut pm, &fonts, word, lx, ly, s(13.0), false, &text);
                lx += adv + measure_text(&fonts, " ", s(13.0), false);
            }
            ly += s(22.0);
        }
        y += rh + s(12.0);
    }
    // Footer phải, mono nhỏ.
    let footer = get_str(spec, "footer").unwrap_or("JOHNTRAN-RS");
    let fw = measure_text(&fonts, footer, s(8.5), false);
    draw_text(
        &mut pm,
        &fonts,
        footer,
        w as f32 - s(28.0) - fw,
        h as f32 - s(18.0),
        s(8.5),
        false,
        &muted,
    );
    pm
}

/// Thẻ rank / level-up — port mẫu 1 (discord-card-canvas, rank card
/// 1000×250, chỉ lấy BỐ CỤC/ý tưởng, không copy code): avatar trái +
/// viền accent, tên màu accent, số LVL/RANK lớn (60px mono đậm), thanh
/// XP tiến độ. Màu Aurora Flat cố định (nền #0a0f1a, panel #101c2e,
/// chữ mô tả #8fa3b8, JetBrains Mono cho nhãn/số); accent đổi theo
/// palette (`RankPalette`: Cyan mặc định #62dcff / Orange #ff9f43 —
/// giữ nguyên bố cục, chỉ đổi màu accent).
/// Spec: { "type": "rank-card", "name", "level", "xp", "xpNeeded",
///         "rank" (0 = chưa biết), "avatarPath" ("" = monogram),
///         "levelUp" (true = nhãn "LEVEL UP!", false = "RANK"),
///         "palette": "cyan" | "orange" }.
fn render_rank_card(spec: &Value) -> Pixmap {
    use crate::menu_style::{FLAT_INK2, FLAT_MUTE, RankPalette};
    let fonts = Fonts::load();
    let w = WIDTH;
    let h = s(250.0) as u32;
    let mut pm = new_pixmap(w, h);
    flat_bg(&mut pm, w, h);
    let accent = Rgba::from_hex(RankPalette::from_spec(spec).accent_hex(), 1.0);
    let ink2 = Rgba::from_hex(FLAT_INK2, 1.0);
    let muted = Rgba::from_hex(FLAT_MUTE, 1.0);

    // Avatar trái + viền accent (ảnh thật khi có avatarPath, không thì
    // monogram như mọi thẻ khác; viền vẽ lại bằng accent của palette
    // vì draw_avatar tự vẽ viền cyan khi fallback).
    let name = sanitize_glyphs(get_str(spec, "name").unwrap_or("Người dùng"));
    let avatar_path = get_str(spec, "avatarPath").filter(|p| !p.is_empty());
    let av_d = s(140.0);
    let av_cx = s(24.0) + av_d / 2.0;
    let av_cy = h as f32 / 2.0;
    draw_avatar(&mut pm, &fonts, av_cx, av_cy, av_d, &name, avatar_path);
    stroke_circle(
        &mut pm,
        av_cx,
        av_cy,
        av_d / 2.0,
        &accent,
        s(3.0),
    );

    // Nhãn + tên (tên màu accent, như mẫu 1).
    let text_x = s(190.0);
    let level_up = spec
        .get("levelUp")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    draw_text_mono(
        &mut pm,
        &fonts,
        if level_up { "LEVEL UP!" } else { "RANK" },
        text_x,
        s(72.0),
        s(11.0),
        true,
        &accent,
    );
    draw_text_max(
        &mut pm,
        &fonts,
        &name,
        text_x,
        s(108.0),
        s(250.0),
        s(26.0),
        true,
        &accent,
    );

    // Số LVL / RANK lớn (60px mono đậm) — 2 khối phải.
    let level = get_i64(spec, "level", 1).max(1);
    let rank = get_i64(spec, "rank", 0);
    for (i, (label, num, num_color)) in [
        ("LVL", level.to_string(), accent),
        (
            "RANK",
            if rank > 0 {
                format!("#{rank}")
            } else {
                "—".to_string()
            },
            if rank > 0 { accent } else { muted },
        ),
    ]
    .iter()
    .enumerate()
    {
        let bx = s(450.0) + i as f32 * s(150.0);
        draw_text_mono(&mut pm, &fonts, label, bx, s(72.0), s(11.0), true, &muted);
        draw_text_mono(&mut pm, &fonts, num, bx, s(126.0), s(60.0), true, num_color);
    }

    // Thanh XP tiến độ + dòng EXP mono.
    let xp = get_i64(spec, "xp", 0).max(0);
    let need = get_i64(spec, "xpNeeded", 0).max(0);
    let bar_x = text_x;
    let bar_w = w as f32 - s(24.0) - bar_x;
    let bar_y = s(165.0);
    let bar_h = s(12.0);
    fill_rounded_rect(
        &mut pm,
        bar_x,
        bar_y,
        bar_w,
        bar_h,
        bar_h / 2.0,
        &Rgba(255, 255, 255, 0.10),
    );
    let pct = if need > 0 {
        (xp as f32 / need as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if pct > 0.0 {
        fill_rounded_rect(
            &mut pm,
            bar_x,
            bar_y,
            (bar_w * pct).max(s(8.0)),
            bar_h,
            bar_h / 2.0,
            &accent,
        );
    }
    let exp_txt = if need > 0 {
        format!("EXP {xp}/{need}")
    } else {
        format!("EXP {xp}")
    };
    draw_text_mono(&mut pm, &fonts, &exp_txt, bar_x, s(200.0), s(11.0), true, &ink2);
    if need > 0 {
        draw_text_mono_right(
            &mut pm,
            &fonts,
            &format!("{}%", (pct * 100.0).round() as i64),
            w as f32 - s(24.0),
            s(200.0),
            s(11.0),
            true,
            &muted,
        );
    }
    // Chân phải, mono nhỏ.
    draw_text_mono_right(
        &mut pm,
        &fonts,
        "JOHNTRAN",
        w as f32 - s(24.0),
        s(236.0),
        s(10.0),
        true,
        &muted,
    );
    pm
}

/// Thẻ card generic — JS index.js renderCardToFile.
/// Spec: { chip, brand?, title, subtitle?, sections: [{ title, lines: [..] }],
///         footer? }.
fn render_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let sections = get_arr(spec, "sections");
    let title = get_str(spec, "title").unwrap_or("JOHNTRAN");
    let subtitle = get_str(spec, "subtitle").unwrap_or("");
    // Đo chiều cao như JS measureContent.
    let mut content_h = s(120.0);
    let title_lines = wrap_text_lines(&fonts, title, s(29.0), true, w as f32 - s(60.0)).len() as f32;
    content_h += title_lines * s(38.0);
    if !subtitle.is_empty() {
        let sl = wrap_text_lines(&fonts, subtitle, s(14.0), false, w as f32 - s(60.0)).len() as f32;
        content_h += sl * s(22.0);
    }
    content_h += s(10.0);
    for sec in sections {
        let lines = get_arr(sec, "lines");
        content_h += s(64.0) + lines.len() as f32 * s(27.0);
    }
    content_h += s(40.0);
    let h = (content_h.max(s(230.0)) as u32).max(1);
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let chip = get_str(spec, "chip").unwrap_or("JOHNTRAN");
    let brand = get_str(spec, "brand").unwrap_or("JOHNTRAN");
    let label_txt = format!("{chip} / {brand}");
    draw_text(
        &mut pm,
        &fonts,
        &label_spaced(&label_txt.to_uppercase()),
        s(30.0),
        s(40.0),
        s(9.0),
        true,
        &tc.accent,
    );
    let mut y = s(52.0);
    for ln in wrap_text_lines(&fonts, title, s(29.0), true, w as f32 - s(60.0)) {
        draw_text_shadowed(&mut pm, &fonts, &ln, s(30.0), y + s(30.0), s(29.0), true, &text);
        y += s(38.0);
    }
    if !subtitle.is_empty() {
        for ln in wrap_text_lines(&fonts, subtitle, s(14.0), false, w as f32 - s(60.0)) {
            draw_text(&mut pm, &fonts, &ln, s(30.0), y + s(18.0), s(14.0), false, &muted);
            y += s(22.0);
        }
    }
    y += s(16.0);
    for (i, sec) in sections.iter().enumerate() {
        let lines = get_arr(sec, "lines");
        let sh = s(64.0) + lines.len() as f32 * s(27.0);
        panel_aurora(&mut pm, s(30.0), y, w as f32 - s(60.0), sh, s(12.0), None);
        let num = format!("{:02}", i + 1);
        draw_text(
            &mut pm,
            &fonts,
            &num,
            s(30.0) + s(14.0),
            y + s(26.0),
            s(11.0),
            true,
            &tc.accent,
        );
        let st = get_str(sec, "title").unwrap_or("");
        draw_text(
            &mut pm,
            &fonts,
            &label_spaced(&st.to_uppercase()),
            s(30.0) + s(44.0),
            y + s(26.0),
            s(9.0),
            true,
            &tc.accent,
        );
        let mut ly = y + s(50.0);
        for ln in lines {
            let s_line = ln.as_str().unwrap_or("");
            draw_text(
                &mut pm,
                &fonts,
                s_line,
                s(30.0) + s(14.0),
                ly,
                s(13.0),
                false,
                &text,
            );
            ly += s(27.0);
        }
        y += sh + s(12.0);
    }
    let footer = get_str(spec, "footer").unwrap_or("JOHNTRAN-RS");
    let fw = measure_text(&fonts, footer, s(9.0), false);
    draw_text(
        &mut pm,
        &fonts,
        footer,
        w as f32 - s(30.0) - fw,
        h as f32 - s(16.0),
        s(9.0),
        false,
        &muted,
    );
    pm
}

// ---------------------------------------------------------------------------
// NHẠC — core/canvas/music.js (renderSearchGrid / renderNowPlaying)
// ---------------------------------------------------------------------------

/// Cover fallback khi không có thumbnail — JS fallbackCover:
/// gradient chéo + đĩa vinyl + "♫" + "JOHNTRAN / MUSIC".
/// Cover dự phòng khi không có ảnh (media-card): phẳng SURFACE2 +
/// đĩa vinyl phẳng + ký tự ♫ (TEMPLATE §8 — không gradient).
fn draw_fallback_cover(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, size: f32, seed: u64) {
    let _ = seed;
    fill_round_rect(
        pm,
        x,
        y,
        size,
        size,
        s(12.0),
        Rgba::from_hex("#16273f", 1.0),
    );
    // Đĩa vinyl: vòng tròn tối + lỗ giữa.
    let cx = x + size / 2.0;
    let cy = y + size / 2.0;
    fill_circle(pm, cx, cy, size * 0.32, &Rgba::from_hex("#0a0f1e", 1.0));
    stroke_circle(pm, cx, cy, size * 0.32, &Rgba::from_hex("#62dcff", 0.35), s(1.0));
    fill_circle(pm, cx, cy, size * 0.10, &Rgba::from_hex("#62dcff", 0.85));
    draw_text_centered(
        pm,
        fonts,
        "♫",
        cx,
        cy + size * 0.10,
        size * 0.28,
        true,
        &Rgba::from_hex("#f4f9ff", 0.9),
    );
    draw_text_centered(
        pm,
        fonts,
        "JOHNTRAN / MUSIC",
        cx,
        y + size - s(16.0),
        s(8.0),
        true,
        &Rgba::from_hex("#a9bfd8", 0.9),
    );
}

/// Lưới tìm nhạc — JS renderSearchGrid.
/// Spec: { query, tracks: [{ title, artist, duration?, views?, thumbnailPath? }],
///         page, totalPages, source?, prefix? }.
/// Kết quả tìm nhạc /scl — dạng HÀNG (mẫu NDQ search-canvas.js, chỉ lấy
/// BỐ CỤC/ý tưởng, không copy code): mỗi bài 1 hàng 130px — badge hạng
/// xanh #4CAF50 + số thứ tự, thumb TRÒN 120px, vạch chia dọc, tiêu đề +
/// nghệ sĩ + stats nối bằng " • ". Nhóm chọn mẫu 7 "Aurora Flat" thì
/// nền/panel/màu chữ dùng token Flat cố định, còn lại giữ Aurora cũ
/// (cùng bố cục hàng, chỉ đổi token).
fn render_search_grid(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let tracks = get_arr(spec, "tracks");
    let per_page = 9usize;
    let pad = s(24.0);
    let row_pitch = s(150.0);
    let row_h = s(130.0);
    let thumb_d = s(120.0);
    let header_h = s(112.0);
    let footer_h = s(106.0);
    let shown = tracks.len().min(per_page);
    let h = (header_h + shown as f32 * row_pitch + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    // Token theo style: Flat (mẫu 7) → màu cố định; Aurora cũ → palette.
    let flat = crate::menu_style::flat_enabled(spec);
    let (text, muted, accent) = if flat {
        use crate::menu_style::{FLAT_ACCENT, FLAT_INK, FLAT_MUTE};
        flat_bg(&mut pm, w, h);
        (
            Rgba::from_hex(FLAT_INK, 1.0),
            Rgba::from_hex(FLAT_MUTE, 1.0),
            Rgba::from_hex(FLAT_ACCENT, 1.0),
        )
    } else {
        paint_aurora_background(&mut pm, w, h);
        (pal.ink, pal.mute, pal.accent)
    };
    // Màu tiêu đề header: Flat → accent cố định; Aurora cũ → accent
    // randomize_text như trước.
    let head_accent = if flat { accent } else { tc.accent };

    let query = get_str(spec, "query").unwrap_or("");
    let source = get_str(spec, "source").unwrap_or("SoundCloud");
    draw_text(
        &mut pm,
        &fonts,
        &format!("JOHNTRAN / {}", source.to_uppercase()),
        pad,
        s(44.0),
        s(9.0),
        true,
        &head_accent,
    );
    draw_text_shadowed(
        &mut pm,
        &fonts,
        &format!("KẾT QUẢ: {}", query.to_uppercase()),
        pad,
        s(76.0),
        s(24.0),
        true,
        &text,
    );
    let page = get_i64(spec, "page", 1);
    let total_pages = get_i64(spec, "totalPages", 1);
    let page_txt = format!("TRANG {page}/{total_pages}");
    let pw = measure_text(&fonts, &page_txt, s(10.0), true);
    draw_text(
        &mut pm,
        &fonts,
        &page_txt,
        w as f32 - pad - pw,
        s(48.0),
        s(10.0),
        true,
        &muted,
    );

    for (i, t) in tracks.iter().take(per_page).enumerate() {
        let y = header_h + i as f32 * row_pitch;
        let x = pad;
        let row_w = w as f32 - 2.0 * pad;
        if flat {
            flat_panel(&mut pm, x, y, row_w, row_h, s(10.0));
        } else {
            panel_aurora(&mut pm, x, y, row_w, row_h, s(10.0), None);
        }
        // Badge hạng xanh + số thứ tự (góc trái hàng).
        let badge_w = s(50.0);
        let badge_h = s(40.0);
        fill_rounded_rect(
            &mut pm,
            x,
            y,
            badge_w,
            badge_h,
            s(10.0),
            &Rgba::from_hex("#4CAF50", 1.0),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &format!("{}", i + 1),
            x + badge_w / 2.0,
            y + s(28.0),
            s(24.0),
            true,
            &Rgba::from_hex("#ffffff", 1.0),
        );
        // Thumb tròn 120px + viền; thiếu ảnh thì vòng tròn phẳng + ♪.
        let thumb_x = x + badge_w + s(15.0);
        let thumb_y = y + s(5.0);
        let thumb_cx = thumb_x + thumb_d / 2.0;
        let thumb_cy = thumb_y + thumb_d / 2.0;
        let thumb = get_str(t, "thumbnailPath");
        let drew_thumb = thumb
            .map(|p| {
                draw_cover_image(
                    &mut pm,
                    p,
                    thumb_x,
                    thumb_y,
                    thumb_d,
                    thumb_d,
                    Clip::Circle {
                        cx: thumb_cx,
                        cy: thumb_cy,
                        r: thumb_d / 2.0,
                    },
                )
            })
            .unwrap_or(false);
        if !drew_thumb {
            fill_circle(
                &mut pm,
                thumb_cx,
                thumb_cy,
                thumb_d / 2.0,
                &Rgba::from_hex("#16273f", 1.0),
            );
            draw_text_centered(
                &mut pm,
                &fonts,
                "♪",
                thumb_cx,
                thumb_cy + s(14.0),
                s(40.0),
                true,
                &accent,
            );
        }
        stroke_circle(
            &mut pm,
            thumb_cx,
            thumb_cy,
            thumb_d / 2.0,
            &Rgba(255, 255, 255, 0.35),
            s(1.0),
        );
        // Vạch chia dọc giữa thumb và text.
        let div_x = thumb_x + thumb_d + s(20.0);
        fill_rect(
            &mut pm,
            div_x,
            thumb_y + s(15.0),
            s(3.0),
            s(90.0),
            Rgba(255, 255, 255, 0.2),
        );
        // Tiêu đề + nghệ sĩ + stats nối bằng " • ".
        let text_x = div_x + s(20.0);
        let text_w = x + row_w - s(16.0) - text_x;
        let title = get_str(t, "title").unwrap_or("Không tên");
        draw_text_max(
            &mut pm,
            &fonts,
            title,
            text_x,
            y + s(45.0),
            text_w,
            s(24.0),
            true,
            &text,
        );
        let artist = get_str(t, "artist").unwrap_or("Không rõ");
        draw_text_max(
            &mut pm,
            &fonts,
            artist,
            text_x,
            y + s(80.0),
            text_w,
            s(20.0),
            false,
            &muted,
        );
        let dur = get_str(t, "duration").unwrap_or("");
        let views = get_str(t, "views").unwrap_or("");
        let likes = get_str(t, "likes").unwrap_or("");
        let stats_parts: Vec<&str> = [dur, views, likes]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        if !stats_parts.is_empty() {
            draw_text_mono_max(
                &mut pm,
                &fonts,
                &stats_parts.join(" • "),
                text_x,
                y + s(115.0),
                text_w,
                s(14.0),
                false,
                &muted,
            );
        }
    }

    // Footer: 3 nút + gợi ý.
    let fy = h as f32 - s(88.0);
    let prefix = get_str(spec, "prefix").unwrap_or("/");
    let hint = format!("Dùng {prefix}scl <số> để tải bài hát");
    draw_text_centered(
        &mut pm,
        &fonts,
        &hint,
        w as f32 / 2.0,
        fy + s(14.0),
        s(10.0),
        false,
        &muted,
    );
    let btn_w = s(96.0);
    let btn_h = s(28.0);
    let total_btn_w = 3.0 * btn_w + 2.0 * s(12.0);
    let bx = (w as f32 - total_btn_w) / 2.0;
    let by = fy + s(28.0);
    let labels = ["◀ PREV", "✕ OUT", "NEXT ▶"];
    for (i, lab) in labels.iter().enumerate() {
        let x = bx + i as f32 * (btn_w + s(12.0));
        let is_out = i == 1;
        let col = if is_out {
            Rgba::from_hex("#a9bfd8", 1.0)
        } else {
            accent
        };
        button(&mut pm, &fonts, x, by, btn_w, btn_h, lab, col);
    }
    pm
}

/// Bảng mục khung Discord /stk — layout ảnh mẫu 1 user gửi 2026-11-27:
/// tiêu đề + phụ đề giữa, lưới 3 cột các thẻ mục (ô số + "Mục N: Tên"
/// + pill "#a-#b" + tên khung ví dụ), chân bảng 2 ô hướng dẫn.
/// Spec: { "type": "stk-categories", "totalFrames": 188,
///   "categories": [{ "id", "name", "first", "last", "examples" }],
///   "footerLeft", "footerRight" }.
/// Ô icon vẽ SỐ mục đậm trên nền accent: emoji không vẽ được vì font
/// hệ thống không có glyph emoji (fontdue bỏ ký tự thiếu — xem ghi chú
/// đầu file); text caption kèm theo vẫn giữ đủ emoji.
fn render_stk_categories(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let cats = get_arr(spec, "categories");
    let cols = 3usize;
    let gap = s(12.0);
    let pad = s(24.0);
    let card_w = (w as f32 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let card_h = s(74.0);
    let rows = (cats.len() + cols - 1) / cols;
    let header_h = s(96.0);
    let footer_h = s(66.0);
    let h = (header_h + rows as f32 * (card_h + gap) + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    // Tiêu đề gradient xanh-tím trong ảnh mẫu: tiny-skia không tô
    // gradient cho chữ nên dùng màu xanh-tím đặc gần nhất.
    let title_color = tc.accent;

    let total = get_i64(spec, "totalFrames", 188);
    let title = format!("BẢNG MỤC KHUNG AVATAR DISCORD ({total} KHUNG)");
    draw_text_centered_shadowed(
        &mut pm,
        &fonts,
        &title,
        w as f32 / 2.0,
        s(38.0),
        s(19.0),
        true,
        &title_color,
    );
    let subtitle = format!(
        "Bộ sưu tập {total} khung động độc quyền Discord chia theo {} chủ đề thịnh hành",
        cats.len()
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        &subtitle,
        w as f32 / 2.0,
        s(62.0),
        s(11.0),
        false,
        &muted,
    );

    for (i, c) in cats.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (card_w + gap);
        let gy = header_h + row as f32 * (card_h + gap);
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
        let id = get_i64(c, "id", 0);
        let name = get_str(c, "name").unwrap_or("");
        let first = get_i64(c, "first", 0);
        let last = get_i64(c, "last", 0);
        let examples = get_str(c, "examples").unwrap_or("");
        // Ô số mục (thay icon emoji).
        let tile_s = s(40.0);
        let tx = x + s(12.0);
        let ty = gy + (card_h - tile_s) / 2.0;
        fill_rounded_rect(
            &mut pm,
            tx,
            ty,
            tile_s,
            tile_s,
            s(10.0),
            &Rgba::from_hex("#123a5e", 0.9),
        );
        stroke_rounded_rect(
            &mut pm,
            tx,
            ty,
            tile_s,
            tile_s,
            s(10.0),
            &Rgba::from_hex("#62dcff", 0.35),
            s(1.0),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &format!("{id}"),
            tx + tile_s / 2.0,
            ty + tile_s / 2.0 + s(6.0),
            s(16.0),
            true,
            &accent,
        );
        // Pill "#a-#b" góc phải trên.
        let pill = format!("#{first}-#{last}");
        let pw = measure_text(&fonts, &pill, s(9.0), true) + s(12.0);
        let px = x + card_w - s(10.0) - pw;
        fill_rounded_rect(
            &mut pm,
            px,
            gy + s(10.0),
            pw,
            s(16.0),
            s(8.0),
            &Rgba::from_hex("#2b7fff", 1.0),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &pill,
            px + pw / 2.0,
            gy + s(21.0),
            s(9.0),
            true,
            &Rgba::from_hex("#ffffff", 1.0),
        );
        // Tên mục + tên khung ví dụ.
        let nx = tx + tile_s + s(10.0);
        let title = format!("Mục {id}: {name}");
        draw_text_max(
            &mut pm,
            &fonts,
            &title,
            nx,
            gy + s(26.0),
            px - nx - s(6.0),
            s(12.5),
            true,
            &text,
        );
        draw_text_max(
            &mut pm,
            &fonts,
            examples,
            nx,
            gy + s(46.0),
            card_w - (nx - x) - s(10.0),
            s(10.5),
            false,
            &muted,
        );
    }

    // Chân bảng: thanh kính mờ, 2 ô hướng dẫn (trái / phải).
    let fy = h as f32 - s(56.0);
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
    let left = get_str(spec, "footerLeft").unwrap_or("");
    let right = get_str(spec, "footerRight").unwrap_or("");
    let half = (w as f32 - 2.0 * pad - s(24.0)) / 2.0;
    draw_text_max(
        &mut pm,
        &fonts,
        left,
        pad + s(12.0),
        fy + s(28.0),
        half,
        s(10.5),
        false,
        &text,
    );
    let rw = measure_text(&fonts, right, s(10.5), false).min(half);
    draw_text(
        &mut pm,
        &fonts,
        right,
        w as f32 - pad - s(12.0) - rw,
        fy + s(28.0),
        s(10.5),
        false,
        &text,
    );
    pm
}

/// Chi tiết 1 mục khung Discord — layout ảnh mẫu 2 user gửi 2026-11-27:
/// tiêu đề + phụ đề, lưới 5×4 ô khung (ảnh xem trước THẬT của khung
/// trên nền tròn tối + pill "#số" + tên khung), chân bảng 2 ô.
/// Spec: { "type": "stk-category", "categoryId", "categoryName",
///   "first", "last", "page", "totalPages",
///   "frames": [{ "id", "name", "previewPath" }],
///   "footerLeft", "footerRight" }.
/// `previewPath` là file PNG tạm của frame đầu APNG (router chuẩn bị
/// từ local cache); thiếu ảnh thì vẽ số khung lớn trong vòng tròn
/// (không bịa ảnh minh họa).
fn render_stk_category(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let frames = get_arr(spec, "frames");
    let per_page = 20usize;
    let shown = frames.len().min(per_page);
    let cols = 5usize;
    let gap = s(10.0);
    let pad = s(24.0);
    let cell_w = (w as f32 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let cell_h = s(168.0);
    let rows = (shown + cols - 1) / cols;
    let header_h = s(100.0);
    let footer_h = s(66.0);
    let h = (header_h + rows as f32 * (cell_h + gap) + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    let title_color = tc.accent;

    let cat_id = get_i64(spec, "categoryId", 0);
    let name = get_str(spec, "categoryName").unwrap_or("");
    let first = get_i64(spec, "first", 0);
    let last = get_i64(spec, "last", 0);
    let page = get_i64(spec, "page", 1);
    let total_pages = get_i64(spec, "totalPages", 1);
    let title = format!("DISCORD DECORATION — MỤC {cat_id}: {}", name.to_uppercase());
    draw_text_centered_shadowed(
        &mut pm,
        &fonts,
        &title,
        w as f32 / 2.0,
        s(38.0),
        s(18.0),
        true,
        &title_color,
    );
    let subtitle = format!(
        "Bộ sưu tập khung #{first} đến #{last} • Gõ stk dis <số> để ghép vào avatar"
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        &subtitle,
        w as f32 / 2.0,
        s(62.0),
        s(11.0),
        false,
        &muted,
    );
    if total_pages > 1 {
        let pt = format!("TRANG {page}/{total_pages}");
        let pw = measure_text(&fonts, &pt, s(10.0), true);
        draw_text(
            &mut pm,
            &fonts,
            &pt,
            w as f32 - pad - pw,
            s(20.0),
            s(10.0),
            true,
            &muted,
        );
    }

    for (i, f) in frames.iter().take(per_page).enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = pad + col as f32 * (cell_w + gap);
        let y = header_h + row as f32 * (cell_h + gap);
        panel_aurora(&mut pm, x, y, cell_w, cell_h, s(12.0), None);
        // Vòng tròn tối + ảnh xem trước thật của khung.
        let r = (cell_w - s(28.0)) / 2.0;
        let cx = x + cell_w / 2.0;
        let cy = y + s(14.0) + r;
        fill_circle(&mut pm, cx, cy, r, &Rgba::from_hex("#16283f", 1.0));
        stroke_circle(
            &mut pm,
            cx,
            cy,
            r,
            &Rgba::from_hex("#62dcff", 0.25),
            s(1.0),
        );
        let preview = get_str(f, "previewPath").unwrap_or("");
        let drew = if preview.is_empty() {
            false
        } else {
            draw_cover_image(
                &mut pm,
                preview,
                cx - r,
                cy - r,
                r * 2.0,
                r * 2.0,
                Clip::Circle { cx, cy, r },
            )
        };
        if !drew {
            let id_txt = format!("#{}", get_i64(f, "id", 0));
            draw_text_centered(
                &mut pm,
                &fonts,
                &id_txt,
                cx,
                cy + s(6.0),
                s(16.0),
                true,
                &accent,
            );
        }
        // Pill "#n" + tên khung.
        let id = get_i64(f, "id", 0);
        let pill = format!("#{id}");
        let pw = measure_text(&fonts, &pill, s(10.0), true) + s(14.0);
        let px = cx - pw / 2.0;
        let py = cy + r + s(8.0);
        fill_rounded_rect(
            &mut pm,
            px,
            py,
            pw,
            s(18.0),
            s(9.0),
            &Rgba::from_hex("#2b7fff", 1.0),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &pill,
            cx,
            py + s(13.0),
            s(10.0),
            true,
            &Rgba::from_hex("#ffffff", 1.0),
        );
        let fname = get_str(f, "name").unwrap_or("");
        let fitted =
            crate::theme::truncate_text(&fonts, "JT-Bold", fname, s(11.5), cell_w - s(16.0));
        draw_text_centered(
            &mut pm,
            &fonts,
            &fitted,
            cx,
            py + s(32.0),
            s(11.5),
            true,
            &text,
        );
    }

    // Chân bảng: thanh kính mờ, 2 ô hướng dẫn (trái / phải).
    let fy = h as f32 - s(56.0);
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
    let left = get_str(spec, "footerLeft").unwrap_or("");
    let right = get_str(spec, "footerRight").unwrap_or("");
    let half = (w as f32 - 2.0 * pad - s(24.0)) / 2.0;
    draw_text_max(
        &mut pm,
        &fonts,
        left,
        pad + s(12.0),
        fy + s(28.0),
        half,
        s(10.5),
        false,
        &text,
    );
    let rw = measure_text(&fonts, right, s(10.5), false).min(half);
    draw_text(
        &mut pm,
        &fonts,
        right,
        w as f32 - pad - s(12.0) - rw,
        fy + s(28.0),
        s(10.5),
        false,
        &text,
    );
    pm
}


/// Đang phát — JS renderNowPlaying.
/// Spec: { title, artist, duration?, thumbnailPath?, status? }.
fn render_now_playing(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let cover = s(280.0);
    // Cao 640 (cũ 570): thêm hàng stats dưới nghệ sĩ; TIME pill + panel
    // dưới dời xuống để không đè nhau (bản cũ pill đã chạm panel).
    let h = s(640.0) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    draw_text(
        &mut pm,
        &fonts,
        "JOHNTRAN / MUSIC",
        s(24.0),
        s(44.0),
        s(9.0),
        true,
        &tc.accent,
    );
    draw_text_shadowed(
        &mut pm,
        &fonts,
        "ĐANG PHÁT",
        s(24.0),
        s(78.0),
        s(30.0),
        true,
        &text,
    );
    let cx = w as f32 / 2.0;
    let cy = s(110.0);
    let thumb = get_str(spec, "thumbnailPath");
    let drew = thumb
        .map(|p| {
            draw_cover_image(
                &mut pm,
                p,
                cx - cover / 2.0,
                cy,
                cover,
                cover,
                Clip::RoundRect {
                    x: cx - cover / 2.0,
                    y: cy,
                    w: cover,
                    h: cover,
                    r: s(14.0),
                },
            )
        })
        .unwrap_or(false);
    if !drew {
        draw_fallback_cover(&mut pm, &fonts, cx - cover / 2.0, cy, cover, 3);
    }
    stroke_rounded_rect(
        &mut pm,
        cx - cover / 2.0,
        cy,
        cover,
        cover,
        s(14.0),
        &Rgba::from_hex("#62dcff", 0.45),
        s(1.5),
    );
    // Badge nguồn (mẫu NDQ music-canvas: icon nguồn góc thumb) — không
    // có asset icon SoundCloud trong repo và đường render không được gọi
    // mạng, nên vẽ huy hiệu tròn accent + 2 chữ cái đầu của nguồn
    // ("SC" cho SoundCloud), góc dưới-phải thumb.
    if let Some(source) = get_str(spec, "source").filter(|s| !s.trim().is_empty()) {
        let code: String = source
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        if !code.is_empty() {
            let badge_r = s(22.0);
            let badge_cx = cx + cover / 2.0 - s(16.0);
            let badge_cy = cy + cover - s(16.0);
            fill_circle(&mut pm, badge_cx, badge_cy, badge_r, &pal.accent);
            stroke_circle(
                &mut pm,
                badge_cx,
                badge_cy,
                badge_r,
                &Rgba::from_hex("#040d1d", 0.9),
                s(1.5),
            );
            draw_text_mono_centered(
                &mut pm,
                &fonts,
                &code,
                badge_cx,
                badge_cy + s(4.0),
                s(12.0),
                true,
                &Rgba::from_hex("#0a0f1a", 1.0),
            );
        }
    }
    let title = get_str(spec, "title").unwrap_or("Không tên");
    let ty = cy + cover + s(44.0);
    for (i, ln) in wrap_text_lines(&fonts, title, s(26.0), true, w as f32 - s(80.0))
        .iter()
        .take(2)
        .enumerate()
    {
        draw_text_centered(
            &mut pm,
            &fonts,
            ln,
            cx,
            ty + i as f32 * s(32.0),
            s(26.0),
            true,
            &text,
        );
    }
    let artist = get_str(spec, "artist").unwrap_or("Không rõ");
    draw_text_centered(
        &mut pm,
        &fonts,
        artist,
        cx,
        ty + s(66.0),
        s(15.0),
        false,
        &muted,
    );
    // Hàng stats nhỏ (mẫu NDQ music-canvas) — chỉ hiện stat nào API có
    // số: router chỉ nhét "plays"/"likes" khi > 0, renderer nối bằng " • ".
    let plays = get_str(spec, "plays").unwrap_or("");
    let likes = get_str(spec, "likes").unwrap_or("");
    let stats_parts: Vec<&str> = [plays, likes]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if !stats_parts.is_empty() {
        draw_text_mono_centered(
            &mut pm,
            &fonts,
            &stats_parts.join(" • "),
            cx,
            ty + s(92.0),
            s(13.0),
            false,
            &muted,
        );
    }
    let dur = get_str(spec, "duration").unwrap_or("");
    if !dur.is_empty() {
        let pill = format!("TIME  {dur}");
        let pw = measure_text(&fonts, &pill, s(11.0), true) + s(24.0);
        fill_rounded_rect(
            &mut pm,
            cx - pw / 2.0,
            ty + s(112.0),
            pw,
            s(24.0),
            s(12.0),
            &Rgba::from_hex("#62dcff", 0.16),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &pill,
            cx,
            ty + s(128.0),
            s(11.0),
            true,
            &tc.accent,
        );
    }
    // Panel dưới: trạng thái chuẩn bị file.
    let status = get_str(spec, "status").unwrap_or("Đang chuẩn bị tệp âm thanh...");
    panel_aurora(&mut pm, s(24.0), h as f32 - s(64.0), w as f32 - s(48.0), s(40.0), s(10.0), None);
    draw_text_centered(
        &mut pm,
        &fonts,
        status,
        cx,
        h as f32 - s(38.0),
        s(11.0),
        false,
        &muted,
    );
    pm
}

// ---------------------------------------------------------------------------
/// Kết quả /get dis: danh sách khung mới đã thêm (id + tên + mục),
/// tổng khung động + số khung mới còn lại trên web.
/// Spec: { "type": "stk-get-result", "added", "total", "remaining",
///         "frames": [{ "id", "name", "category" }],
///         "newCategories": [{ "id", "name" }] }.
fn render_stk_get_result(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let added = get_i64(spec, "added", 0);
    let total = get_i64(spec, "total", 200);
    let remaining = get_i64(spec, "remaining", 0);
    let frames = get_arr(spec, "frames");
    let new_cats = get_arr(spec, "newCategories");
    let row_h = s(26.0);
    let header_h = s(96.0);
    let footer_h = s(54.0);
    let rows = frames.len();
    let h = (header_h + rows as f32 * row_h + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    let title_color = tc.accent;
    let title = format!("ĐÃ THÊM {added} KHUNG DISCORD MỚI");
    draw_text_centered_shadowed(
        &mut pm,
        &fonts,
        &title,
        w as f32 / 2.0,
        s(38.0),
        s(19.0),
        true,
        &title_color,
    );
    let subtitle = format!(
        "Tổng {total} khung · Còn {remaining} khung mới trên web Dis — gõ /get dis để lấy tiếp"
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        &subtitle,
        w as f32 / 2.0,
        s(62.0),
        s(11.0),
        false,
        &muted,
    );
    let pad = s(24.0);
    for (i, f) in frames.iter().enumerate() {
        let y = header_h + i as f32 * row_h;
        let id = get_i64(f, "id", 0);
        let name = get_str(f, "name").unwrap_or("");
        let cat = get_str(f, "category").unwrap_or("");
        let line = if cat.is_empty() {
            format!("#{id} — {name}")
        } else {
            format!("#{id} — {name}  ({cat})")
        };
        draw_text_max(
            &mut pm,
            &fonts,
            &line,
            pad,
            y + s(18.0),
            w as f32 - 2.0 * pad,
            s(12.0),
            false,
            &text,
        );
    }
    let footer = if new_cats.is_empty() {
        format!("Xem bảng mục: /stk · Ghép khung: /stk dis <1-{total}>")
    } else {
        let names: Vec<&str> = new_cats
            .iter()
            .filter_map(|c| get_str(c, "name"))
            .collect();
        format!("Mục mới: {} · Xem bảng mục: /stk", names.join(", "))
    };
    draw_text_centered(
        &mut pm,
        &fonts,
        &footer,
        w as f32 / 2.0,
        header_h + rows as f32 * row_h + s(30.0),
        s(11.0),
        false,
        &accent,
    );
    pm
}

/// Top khung /stk dùng nhiều nhất tuần này (lệnh /stk top).
/// Spec: { "type": "stk-top", "total": N, "entries": [{ "id", "name",
/// "count" }] } — entries rỗng → 1 dòng "Chưa có lượt dùng nào".
/// Layout như stk-get-result: header 96 + N hàng × 26 + footer 54.
fn render_stk_top(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let total = get_i64(spec, "total", 0);
    let entries = get_arr(spec, "entries");
    let row_h = s(26.0);
    let header_h = s(96.0);
    let footer_h = s(54.0);
    let rows = entries.len().max(1);
    let h = (header_h + rows as f32 * row_h + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    let title_color = tc.accent;
    draw_text_centered_shadowed(
        &mut pm,
        &fonts,
        "TOP KHUNG /stk — TUẦN NÀY",
        w as f32 / 2.0,
        s(38.0),
        s(19.0),
        true,
        &title_color,
    );
    let subtitle = format!(
        "Lượt ghép thành công trong tuần (thứ 2 → chủ nhật) · Tổng {total} lượt"
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        &subtitle,
        w as f32 / 2.0,
        s(62.0),
        s(11.0),
        false,
        &muted,
    );
    let pad = s(24.0);
    if entries.is_empty() {
        draw_text_max(
            &mut pm,
            &fonts,
            "Chưa có lượt dùng nào trong tuần này.",
            pad,
            header_h + s(18.0),
            w as f32 - 2.0 * pad,
            s(12.0),
            false,
            &text,
        );
    } else {
        for (i, e) in entries.iter().enumerate() {
            let y = header_h + i as f32 * row_h;
            let id = get_i64(e, "id", 0);
            let name = get_str(e, "name").unwrap_or("");
            let count = get_i64(e, "count", 0);
            let rank = format!("#{}  ", i + 1);
            let line = format!("{rank}#{id} — {name}");
            draw_text_max(
                &mut pm,
                &fonts,
                &line,
                pad,
                y + s(18.0),
                w as f32 - 2.0 * pad - s(90.0),
                s(12.0),
                false,
                &text,
            );
            let count_text = format!("{count} lần");
            draw_text(
                &mut pm,
                &fonts,
                &count_text,
                w as f32 - pad - s(70.0),
                y + s(18.0),
                s(12.0),
                true,
                &accent,
            );
        }
    }
    draw_text_centered(
        &mut pm,
        &fonts,
        "/stk random thử vận may · /stk đôi @tên ghép chung khung",
        w as f32 / 2.0,
        header_h + rows as f32 * row_h + s(30.0),
        s(11.0),
        false,
        &accent,
    );
    pm
}

/// Thẻ thông báo ngắn 1 tiêu đề + vài dòng (vd trạng thái random
/// màu — /stk random mau). Spec: { "type": "stk-notice", "title",
/// "lines": [...], "footer": "..." }.
/// Layout: header 96 + N dòng × 26 + footer 54 (N ≥ 1).
fn render_stk_notice(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let title = get_str(spec, "title").unwrap_or("THÔNG BÁO");
    let lines = get_arr(spec, "lines");
    let footer = get_str(spec, "footer").unwrap_or("");
    let row_h = s(26.0);
    let header_h = s(96.0);
    let footer_h = s(54.0);
    let rows = lines.len().max(1);
    let h = (header_h + rows as f32 * row_h + footer_h) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    let title_color = tc.accent;
    draw_text_centered_shadowed(
        &mut pm,
        &fonts,
        title,
        w as f32 / 2.0,
        s(38.0),
        s(19.0),
        true,
        &title_color,
    );
    draw_text_centered(
        &mut pm,
        &fonts,
        "Chế độ theo nhóm — /stk random mau on|off (chỉ admin bot)",
        w as f32 / 2.0,
        s(62.0),
        s(11.0),
        false,
        &muted,
    );
    let pad = s(24.0);
    for (i, line) in lines.iter().enumerate() {
        let y = header_h + i as f32 * row_h;
        let s_line = line.as_str().unwrap_or("");
        draw_text_max(
            &mut pm,
            &fonts,
            s_line,
            pad,
            y + s(18.0),
            w as f32 - 2.0 * pad,
            s(12.0),
            false,
            &text,
        );
    }
    if !footer.is_empty() {
        draw_text_centered(
            &mut pm,
            &fonts,
            footer,
            w as f32 / 2.0,
            header_h + rows as f32 * row_h + s(30.0),
            s(11.0),
            false,
            &accent,
        );
    }
    pm
}

// WELCOME — core/canvas/welcome.js (renderWelcomeCard)
// ---------------------------------------------------------------------------

/// Icon 2 người — JS drawPeopleIcon: đầu tròn + vai bezier, vẽ bằng stroke.
fn draw_people_icon(pm: &mut Pixmap, cx: f32, cy: f32, size: f32, color: &Rgba) {
    let head_r = size * 0.19;
    let hx = cx;
    let hy = cy - size * 0.2;
    if let Some(p) = circle_path(hx, hy, head_r) {
        stroke_path(pm, &p, *color, s(1.8).max(1.3));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx - size * 0.36, cy + size * 0.42);
    pb.cubic_to(
        cx - size * 0.35,
        cy + size * 0.05,
        cx + size * 0.35,
        cy + size * 0.05,
        cx + size * 0.36,
        cy + size * 0.42,
    );
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, *color, s(1.8).max(1.3));
    }
}

/// Avatar thành viên: ảnh local nếu có, không thì monogram + 2 vòng ring
/// (JS drawMemberAvatar: ring trắng r+2 width S(2.2), ring ngoài r+7).
fn draw_member_avatar(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, size: f32, name: &str, path: Option<&str>) {
    let cx = x + size / 2.0;
    let cy = y + size / 2.0;
    draw_avatar(pm, fonts, cx, cy, size, name, path);
    stroke_circle(
        pm,
        cx,
        cy,
        size / 2.0 + s(2.0),
        &Rgba::from_hex("#ffffff", 0.94),
        s(2.2),
    );
    stroke_circle(
        pm,
        cx,
        cy,
        size / 2.0 + s(7.0),
        &Rgba::from_hex("#e6f9ff", 0.48),
        s(0.9).max(1.0),
    );
}

/// Thẻ chào mừng / rời nhóm / cài đặt welcome — JS renderWelcomeCard.
/// Banner: { type:"welcome", mode:"welcome"|"goodbye", memberName,
///   memberAvatarPath?, groupName, footerText?, botName? }.
/// Status: { type:"welcome", mode:"status", groupName, enabled, goodbyeEnabled,
///   prefix?, botName? }.
fn render_welcome_card(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let mode = get_str(spec, "mode").unwrap_or("welcome");
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;

    if mode == "status" {
        let h = s(560.0) as u32;
        let mut pm = new_pixmap(w, h);
        paint_aurora_background_opts(
            &mut pm,
            w,
            h,
            &BgOptions {
                veil_alpha: [0.025, 0.04, 0.055],
                vignette_alpha: 0.055,
                aurora_strength: 0.22,
                ..Default::default()
            },
        );
        let margin = s(32.0);
        let brand_x = margin + s(38.0);
        draw_people_icon(&mut pm, margin + s(15.0), s(39.0), s(25.0), &accent);
        draw_text(&mut pm, &fonts, "JOHNTRAN-RS", brand_x, s(36.0), s(22.0), true, &text);
        draw_text(
            &mut pm,
            &fonts,
            "WELCOME SETTINGS",
            brand_x,
            s(55.0),
            s(10.5),
            true,
            &muted,
        );
        let gs = "GROUP SETTINGS";
        let gw = measure_text(&fonts, gs, s(10.0), true);
        draw_text(
            &mut pm,
            &fonts,
            gs,
            w as f32 - margin - gw,
            s(47.0),
            s(10.0),
            true,
            &tc.accent,
        );
        // Divider.
        let mut pb = PathBuilder::new();
        pb.move_to(margin, s(79.0));
        pb.line_to(w as f32 - margin, s(79.0));
        if let Some(path) = pb.finish() {
            stroke_path(&mut pm, &path, Rgba::from_hex("#62dcff", 0.35), s(0.8).max(1.0));
        }
        draw_text(
            &mut pm,
            &fonts,
            "CHÀO MỪNG THÀNH VIÊN",
            margin,
            s(132.0),
            s(27.0),
            true,
            &text,
        );
        let group = get_str(spec, "groupName").unwrap_or("Cộng đồng JOHNTRAN");
        draw_text(&mut pm, &fonts, group, margin, s(161.0), s(15.0), false, &muted);
        let enabled = spec.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        let goodbye = spec
            .get("goodbyeEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(enabled);
        let sync = enabled == goodbye;
        let status_color = if sync {
            if enabled {
                pal.green
            } else {
                pal.red
            }
        } else {
            accent
        };
        let status_label = if sync {
            if enabled {
                "JOIN + OUT  ·  ĐANG BẬT".to_string()
            } else {
                "JOIN + OUT  ·  ĐANG TẮT".to_string()
            }
        } else {
            format!(
                "CHƯA ĐỒNG BỘ  ·  JOIN {} / OUT {}",
                if enabled { "BẬT" } else { "TẮT" },
                if goodbye { "BẬT" } else { "TẮT" }
            )
        };
        fill_circle(
            &mut pm,
            margin + s(10.0),
            s(222.0),
            s(6.0),
            &status_color,
        );
        draw_text(
            &mut pm,
            &fonts,
            &status_label,
            margin + s(28.0),
            s(227.0),
            s(14.0),
            true,
            &status_color,
        );
        draw_text(
            &mut pm,
            &fonts,
            "Một lệnh duy nhất điều khiển cả JOIN và OUT",
            margin,
            s(270.0),
            s(12.5),
            true,
            &muted,
        );
        let prefix = get_str(spec, "prefix").unwrap_or("/");
        draw_text(
            &mut pm,
            &fonts,
            &format!("{prefix}welcome on    ·  Bật JOIN + OUT"),
            margin,
            s(320.0),
            s(13.5),
            true,
            &text,
        );
        draw_text(
            &mut pm,
            &fonts,
            &format!("{prefix}welcome off   ·  Tắt JOIN + OUT"),
            margin,
            s(352.0),
            s(13.5),
            true,
            &text,
        );
        draw_text(
            &mut pm,
            &fonts,
            &format!("{prefix}welcome test  ·  Xem 2 card + tag bên dưới"),
            margin,
            s(384.0),
            s(13.5),
            true,
            &text,
        );
        let bot = get_str(spec, "botName").unwrap_or("JOHNTRAN");
        let bw = measure_text(&fonts, bot, s(9.0), true);
        draw_text(
            &mut pm,
            &fonts,
            bot,
            w as f32 - margin - bw,
            h as f32 - s(20.0),
            s(9.0),
            true,
            &tc.accent,
        );
        return pm;
    }

    // Banner chào mừng / tạm biệt, H = S(220).
    let h = s(220.0) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background_opts(
        &mut pm,
        w,
        h,
        &BgOptions {
            veil_alpha: [0.17, 0.23, 0.31],
            vignette_alpha: 0.17,
            aurora_strength: 0.13,
            ..Default::default()
        },
    );
    let margin = s(13.0);
    stroke_round_rect(
        &mut pm,
        margin,
        margin,
        w as f32 - margin * 2.0,
        h as f32 - margin * 2.0,
        s(20.0),
        Rgba::from_hex("#62dcff", 0.5),
        s(0.9).max(1.0),
    );
    let is_goodbye = mode == "goodbye";
    let member_name = get_str(spec, "memberName").unwrap_or("Thành viên mới");
    let member = normalize_member(member_name);
    let avatar_size = s(116.0);
    let avatar_x = s(47.0);
    let avatar_y = ((h as f32 - avatar_size) / 2.0).round();
    draw_member_avatar(
        &mut pm,
        &fonts,
        avatar_x,
        avatar_y,
        avatar_size,
        &member,
        get_str(spec, "memberAvatarPath"),
    );
    let text_left = avatar_x + avatar_size + s(34.0);
    let text_right = w as f32 - s(34.0);
    let center = (text_left + text_right) / 2.0;
    let group = clean_text(get_str(spec, "groupName").unwrap_or(""), "Cộng đồng JOHNTRAN");
    draw_text_centered(&mut pm, &fonts, &group, center, s(61.0), s(18.0), true, &text);
    let greet = format!(
        "{}{}",
        if is_goodbye { "Tạm biệt " } else { "Chào mừng " },
        member
    );
    draw_text_centered(&mut pm, &fonts, &greet, center, s(105.0), s(29.0), true, &text);
    draw_text_centered(
        &mut pm,
        &fonts,
        if is_goodbye { "Đã rời nhóm" } else { "Đã tham gia nhóm" },
        center,
        s(143.0),
        s(17.0),
        true,
        &text,
    );
    let footer = clean_text(
        get_str(spec, "footerText").unwrap_or(""),
        if is_goodbye {
            "Cảm ơn bạn đã đồng hành cùng nhóm"
        } else {
            "Chúc bạn có trải nghiệm tuyệt vời"
        },
    );
    draw_text_centered(&mut pm, &fonts, &footer, center, s(181.0), s(12.5), true, &muted);
    let bot = get_str(spec, "botName").unwrap_or("JOHNTRAN");
    let bw = measure_text(&fonts, bot, s(8.5), true);
    draw_text(
        &mut pm,
        &fonts,
        bot,
        text_right - bw,
        h as f32 - s(12.0),
        s(8.5),
        true,
        &tc.accent,
    );
    pm
}

// ---------------------------------------------------------------------------
// THEME — core/canvas/settings.js (renderThemeSettings) + themeBackgrounds.js
// Gallery chọn ẢNH NỀN (không phải màu): 6 ảnh Aurora Muse + random/next/reset.
// ---------------------------------------------------------------------------

/// Gallery /theme — JS renderThemeSettings (H = S(594) với 1 hàng).
/// Chiều cao thẻ gallery theme theo số nền (lưới 3 cột): 6 nền → 967px
/// (test `theme_gallery_renders_750x967` khóa); mỗi hàng thêm +373px.
fn theme_gallery_height(bg_count: usize) -> u32 {
    let rows = bg_count.div_ceil(3).max(1);
    let card_h = s(360.0);
    let gap = s(13.0);
    let card_y0 = s(22.0) + s(86.0) + s(14.0);
    (card_y0
        + rows as f32 * card_h
        + (rows as f32 - 1.0) * gap
        + s(14.0)
        + s(76.0)
        + s(22.0)) as u32
}

/// Spec: { type:"theme", current: 1|2|3 (tùy chọn; vắng thì đọc
///   theme/selection.json), notice? }. current = null → "random".
fn render_theme_settings(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    // Lưới 3 cột, xuống hàng khi quá 3 nền (theme tự thêm làm thư viện
    // dài ra) — chiều cao tính theo số hàng (xem `theme_gallery_height`).
    let bgs = all_backgrounds();
    let rows = bgs.len().div_ceil(3).max(1);
    let card_h = s(360.0);
    let gap = s(13.0);
    let card_y0 = s(22.0) + s(86.0) + s(14.0);
    let h = theme_gallery_height(bgs.len());
    let mut pm = new_pixmap(w, h);
    paint_aurora_background(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;

    // Ảnh đang chọn: từ spec, không thì đọc selection.json (manual mới khóa).
    let selected: Option<String> = match spec.get("current") {
        Some(v) if v.is_number() => Some(v.as_i64().unwrap_or(0).to_string()),
        Some(v) if v.is_string() => {
            let s = v.as_str().unwrap_or("random");
            if s == "random" {
                None
            } else {
                Some(s.to_string())
            }
        }
        _ => {
            let sel = read_theme_selection();
            if sel == "random" {
                None
            } else {
                Some(sel)
            }
        }
    };

    let margin = s(24.0);
    let header_y = s(22.0);
    let header_h = s(86.0);
    panel_aurora(&mut pm, margin, header_y, w as f32 - 2.0 * margin, header_h, s(12.0), None);
    draw_text(
        &mut pm,
        &fonts,
        "JOHNTRAN / PHOTO THEME LIBRARY",
        margin + s(16.0),
        header_y + s(30.0),
        s(9.0),
        true,
        &tc.accent,
    );
    draw_text(
        &mut pm,
        &fonts,
        "AURORA CYBER BACKGROUNDS",
        margin + s(16.0),
        header_y + s(58.0),
        s(21.0),
        true,
        &text,
    );
    let right_txt = match &selected {
        Some(id) => format!("ĐANG CHỌN ẢNH {id}"),
        None => "RANDOM ROTATION".to_string(),
    };
    let rw = measure_text(&fonts, &right_txt, s(9.0), true);
    draw_text(
        &mut pm,
        &fonts,
        &right_txt,
        w as f32 - margin - s(16.0) - rw,
        header_y + s(30.0),
        s(9.0),
        true,
        &tc.accent,
    );

    // Thẻ ảnh: lưới 3 cột (số hàng `rows` tính ở đầu hàm).
    let card_w = (w as f32 - 2.0 * margin - 2.0 * gap) / 3.0;
    let seed = render_seed();
    for (i, bg) in bgs.iter().enumerate() {
        let col = (i % 3) as f32;
        let row = (i / 3) as f32;
        let x = margin + col * (card_w + gap);
        let card_y = card_y0 + row * (card_h + gap);
        let is_sel = selected.as_deref() == Some(bg.id.as_str());
        panel_aurora(&mut pm, x, card_y, card_w, card_h, s(12.0), None);
        // Thumbnail: ảnh thật nếu có trên đĩa, không thì gradient + chữ chờ.
        let thumb_h = card_h - s(86.0);
        let photo = load_theme_photo(&bg.id);
        match photo {
            Some(img) => {
                let resized = image::imageops::resize(
                    &*img,
                    card_w.max(1.0) as u32,
                    thumb_h.max(1.0) as u32,
                    image::imageops::FilterType::Triangle,
                );
                blend_image_clipped(
                    &mut pm,
                    &resized,
                    x as i32,
                    card_y as i32,
                    1.0,
                    Clip::RoundRect {
                        x,
                        y: card_y,
                        w: card_w,
                        h: thumb_h,
                        r: s(12.0),
                    },
                );
            }
            None => {
                // Thumb thiếu ảnh: nền phẳng SURFACE2 (TEMPLATE §8).
                fill_round_rect(
                    &mut pm,
                    x,
                    card_y,
                    card_w,
                    thumb_h,
                    s(12.0),
                    Rgba::from_hex("#16273f", 1.0),
                );
                let wait = "ẢNH SẼ TẢI KHI BOT CÓ KẾT NỐI";
                let ww = measure_text(&fonts, wait, s(8.0), true);
                draw_text(
                    &mut pm,
                    &fonts,
                    wait,
                    x + (card_w - ww) / 2.0,
                    card_y + thumb_h / 2.0,
                    s(8.0),
                    true,
                    &muted,
                );
            }
        }
        // Viền: đang chọn sáng hơn + dày hơn.
        let (border, bw) = if is_sel {
            (Rgba::from_hex("#6effe6", 0.95), s(2.2))
        } else {
            (Rgba::from_hex("#62dcff", 0.70), s(1.0))
        };
        stroke_round_rect(&mut pm, x, card_y, card_w, card_h, s(12.0), border, bw);
        // Badge id.
        fill_round_rect(
            &mut pm,
            x + s(10.0),
            card_y + s(10.0),
            s(34.0),
            s(28.0),
            s(8.0),
            Rgba::from_hex("#040e1e", 0.72),
        );
        draw_text_centered(
            &mut pm,
            &fonts,
            &bg.id,
            x + s(10.0) + s(17.0),
            card_y + s(10.0) + s(19.0),
            s(13.0),
            true,
            &tc.accent,
        );
        // Tên ảnh: màu ngẫu nhiên theo seed render (JS randomTextColor).
        let name_color = random_text_color(&format!("{}:theme-title:{}", bg.id, seed));
        draw_text(
            &mut pm,
            &fonts,
            &bg.name.to_uppercase(),
            x + s(14.0),
            card_y + thumb_h + s(28.0),
            s(10.0),
            true,
            &name_color,
        );
        draw_text(
            &mut pm,
            &fonts,
            "NỀN ẢNH / AURORA CYBER",
            x + s(14.0),
            card_y + thumb_h + s(46.0),
            s(7.4),
            false,
            &muted,
        );
        let (action, action_color) = if is_sel {
            ("ĐANG CHỌN".to_string(), Rgba::from_hex("#8dffe8", 1.0))
        } else {
            (format!("GÕ /theme {}", bg.id), tc.accent)
        };
        draw_text(
            &mut pm,
            &fonts,
            &action,
            x + s(14.0),
            card_y + thumb_h + s(66.0),
            s(8.5),
            true,
            &action_color,
        );
    }

    // Footer: hướng dẫn chọn nền.
    let footer_y = card_y0 + rows as f32 * card_h + (rows as f32 - 1.0) * gap + s(14.0);
    let footer_h = h as f32 - footer_y - s(22.0);
    panel_aurora(&mut pm, margin, footer_y, w as f32 - 2.0 * margin, footer_h, s(12.0), None);
    let chon_nen = format!(
        "CHỌN NỀN: {}",
        bgs.iter()
            .map(|b| format!("/theme {}", b.id))
            .collect::<Vec<_>>()
            .join(" · ")
    );
    draw_text(
        &mut pm,
        &fonts,
        &chon_nen,
        margin + s(16.0),
        footer_y + s(24.0),
        s(10.0),
        true,
        &tc.accent,
    );
    draw_text(
        &mut pm,
        &fonts,
        "NGẪU NHIÊN: /theme random · TIẾP THEO: /theme next · RESET: /theme reset",
        margin + s(16.0),
        footer_y + s(42.0),
        s(8.2),
        false,
        &muted,
    );
    if let Some(notice) = get_str(spec, "notice") {
        if !notice.is_empty() {
            draw_text(
                &mut pm,
                &fonts,
                notice,
                margin + s(16.0),
                footer_y + s(60.0),
                s(9.0),
                true,
                &text,
            );
        }
    }
    pm
}

// ---------------------------------------------------------------------------
// STATUS — core/canvas/status.js (giữ nguyên hành vi bản đã port trước,
// chỉ đổi WIDTH 750 theo config.yml: 1280x896 -> 750x525).
// ---------------------------------------------------------------------------

/// "X ngày Y giờ Z phút" — port đúng JS formatUptime (bỏ ngày khi = 0).
fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days} ngày {hours} giờ {mins} phút")
    } else {
        format!("{hours} giờ {mins} phút")
    }
}

/// 1 ô metric: nhãn + giá trị lớn + thanh tiến độ.
fn draw_metric(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, w: f32, label_txt: &str, value: &str, pct: f64, color: &Rgba) {
    panel_aurora(pm, x, y, w, s(86.0), s(12.0), None);
    draw_text(pm, fonts, label_txt, x + s(14.0), y + s(24.0), s(9.0), true, &Rgba::from_hex("#a9bfd8", 1.0));
    draw_text(pm, fonts, value, x + s(14.0), y + s(56.0), s(22.0), true, color);
    // Thanh tiến độ.
    let bar_x = x + s(14.0);
    let bar_w = w - s(28.0);
    fill_round_rect(pm, bar_x, y + s(68.0), bar_w, s(5.0), s(2.5), Rgba::from_hex("#0c2038", 0.9));
    fill_round_rect(
        pm,
        bar_x,
        y + s(68.0),
        (bar_w * ((pct / 100.0).clamp(0.0, 1.0) as f32)).max(s(5.0)),
        s(5.0),
        s(2.5),
        *color,
    );
    let pct_txt = format!("{pct:.1}%");
    let pw = measure_text(fonts, &pct_txt, s(9.0), true);
    draw_text(pm, fonts, &pct_txt, x + w - s(14.0) - pw, y + s(24.0), s(9.0), true, color);
}

/// 1 dòng info: nhãn trái + giá trị phải.
fn draw_info(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, w: f32, label_txt: &str, value: &str) {
    draw_text(pm, fonts, label_txt, x, y, s(11.0), true, &Rgba::from_hex("#a9bfd8", 1.0));
    let vw = measure_text(fonts, value, s(11.0), false);
    draw_text(pm, fonts, value, x + w - vw, y, s(11.0), false, &Rgba::from_hex("#f4f9ff", 1.0));
}

/// Thẻ status — JS status.js.
/// Spec: { botName, botAvatar, version, prefix, uptimeSecs, cpuLoad1m,
///   ramUsed, ramTotal, diskUsed, diskTotal, netUp?, netDown?, os, kernel,
///   arch, threads?, users?, latencyMs?, group: { name, enabled } }.
/// Các key trên do commands::system::status_spec build (Linux + macOS);
/// thiếu key nào thì ô đó "N/A"/"—" (không sai số).
fn render_status(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let h = s(525.0) as u32;
    let mut pm = new_pixmap(w, h);
    paint_aurora_background_nocache(&mut pm, w, h);
    let text = pal.ink;
    let muted = pal.mute;
    let accent = pal.accent;
    let pad = s(24.0);

    // Header: avatar thật của bot nếu spec có đường dẫn file local
    // (botAvatar do router điền; "" thì giữ icon bot như trước).
    // draw_avatar tự rơi về monogram khi file không đọc được.
    let icon_r = s(22.0);
    let bot_name = get_str(spec, "botName").unwrap_or("JOHNTRAN");
    let bot_avatar = get_str(spec, "botAvatar").filter(|a| !a.is_empty());
    if bot_avatar.is_some() {
        draw_avatar(
            &mut pm,
            &fonts,
            pad + icon_r,
            s(22.0) + icon_r,
            icon_r * 2.0,
            bot_name,
            bot_avatar,
        );
    } else {
        draw_bot_icon(&mut pm, &fonts, pad + icon_r, s(22.0) + icon_r, icon_r);
    }
    draw_text_shadowed(&mut pm, &fonts, "JOHNTRAN-RS", pad + s(54.0), s(37.0), s(22.0), true, &text);
    draw_text(
        &mut pm,
        &fonts,
        "TRẠNG THÁI HỆ THỐNG",
        pad + s(54.0),
        s(56.0),
        s(10.5),
        false,
        &muted,
    );
    let clock = hcm_clock();
    let cw = measure_text(&fonts, &clock, s(13.0), false);
    draw_text(&mut pm, &fonts, &clock, w as f32 - pad - cw, s(42.0), s(13.0), false, &text);

    // Uptime.
    let uptime = format_uptime(get_i64(spec, "uptimeSecs", 0) as u64);
    let up_txt = format!("UPTIME  ·  {uptime}");
    draw_text(&mut pm, &fonts, &up_txt, pad, s(92.0), s(11.0), true, &tc.accent);

    // 4 ô metric.
    let cols = 4usize;
    let gap = s(12.0);
    let mw = (w as f32 - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
    let my = s(104.0);
    let cpu_load = get_f64(spec, "cpuLoad1m", 0.0);
    let cpu_txt = format!("{cpu_load:.2}");
    draw_metric(&mut pm, &fonts, pad, my, mw, "CPU LOAD 1M", &cpu_txt, (cpu_load * 25.0).min(100.0), &accent);
    let ram_used = get_i64(spec, "ramUsed", 0) as u64;
    let ram_total = get_i64(spec, "ramTotal", 0) as u64;
    let ram_txt = if ram_total > 0 {
        format_bytes(ram_used)
    } else {
        "N/A".to_string()
    };
    draw_metric(&mut pm, &fonts, pad + (mw + gap), my, mw, "RAM", &ram_txt, percent(ram_used, ram_total), &pal.green);
    let disk_used = get_i64(spec, "diskUsed", 0) as u64;
    let disk_total = get_i64(spec, "diskTotal", 0) as u64;
    let disk_txt = if disk_total > 0 {
        format_bytes(disk_used)
    } else {
        "N/A".to_string()
    };
    draw_metric(&mut pm, &fonts, pad + 2.0 * (mw + gap), my, mw, "DISK", &disk_txt, percent(disk_used, disk_total), &pal.gold);
    let net_up = get_str(spec, "netUp").unwrap_or("N/A");
    let net_down = get_str(spec, "netDown").unwrap_or("N/A");
    let net_txt = format!("↑{net_up} ↓{net_down}");
    draw_metric(&mut pm, &fonts, pad + 3.0 * (mw + gap), my, mw, "MẠNG", &net_txt, 0.0, &Rgba::from_hex("#b69cff", 1.0));

    // Info panel.
    let iy = s(214.0);
    let ih = s(250.0);
    panel_aurora(&mut pm, pad, iy, w as f32 - 2.0 * pad, ih, s(12.0), None);
    let mut y = iy + s(30.0);
    let row_gap = s(30.0);
    let os = os_display(
        get_str(spec, "os").unwrap_or("linux"),
        get_str(spec, "kernel").unwrap_or(""),
        get_str(spec, "arch").unwrap_or("x64"),
    );
    draw_info(&mut pm, &fonts, pad + s(16.0), y, w as f32 - 2.0 * pad - s(32.0), "HỆ ĐIỀU HÀNH", &os);
    y += row_gap;
    let version = version_display(get_str(spec, "version").unwrap_or("1.0.0"));
    draw_info(
        &mut pm,
        &fonts,
        pad + s(16.0),
        y,
        w as f32 - 2.0 * pad - s(32.0),
        "PHIÊN BẢN",
        &version,
    );
    y += row_gap;
    draw_info(
        &mut pm,
        &fonts,
        pad + s(16.0),
        y,
        w as f32 - 2.0 * pad - s(32.0),
        "PREFIX",
        get_str(spec, "prefix").unwrap_or("/"),
    );
    y += row_gap;
    let threads = get_i64(spec, "threads", -1);
    let users = get_i64(spec, "users", -1);
    let tu = if threads >= 0 && users >= 0 {
        format!("{threads} nhóm · {users} người dùng")
    } else if threads >= 0 {
        format!("{threads} nhóm")
    } else {
        "—".to_string()
    };
    draw_info(&mut pm, &fonts, pad + s(16.0), y, w as f32 - 2.0 * pad - s(32.0), "NGƯỜI DÙNG", &tu);
    y += row_gap;
    let latency = get_i64(spec, "latencyMs", -1);
    let lat = if latency >= 0 {
        format!("{latency} ms")
    } else {
        "—".to_string()
    };
    draw_info(&mut pm, &fonts, pad + s(16.0), y, w as f32 - 2.0 * pad - s(32.0), "ĐỘ TRỄ", &lat);
    y += row_gap;
    draw_info(&mut pm, &fonts, pad + s(16.0), y, w as f32 - 2.0 * pad - s(32.0), "BOT", bot_name);
    y += row_gap;
    // Nhóm hiện tại + trạng thái bật/tắt (pill ONLINE/OFFLINE của JS).
    let group_txt = match spec.get("group") {
        Some(g) => {
            let gname = opt_str(Some(g), "name").unwrap_or("Nhóm hiện tại");
            let gname = if gname.chars().count() > 28 {
                format!("{}…", gname.chars().take(27).collect::<String>())
            } else {
                gname.to_string()
            };
            let enabled = g.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            format!("{gname} · {}", if enabled { "ONLINE" } else { "OFFLINE" })
        }
        None => "—".to_string(),
    };
    draw_info(&mut pm, &fonts, pad + s(16.0), y, w as f32 - 2.0 * pad - s(32.0), "NHÓM", &group_txt);

    // Footer.
    let fw = measure_text(&fonts, bot_name, s(9.0), true);
    draw_text(
        &mut pm,
        &fonts,
        bot_name,
        w as f32 - pad - fw,
        h as f32 - s(18.0),
        s(9.0),
        true,
        &muted,
    );
    pm
}

/// Truy cập field của object con (None nếu cha vắng/không phải object).
fn opt_str<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v.and_then(|x| x.get(key)).and_then(|x| x.as_str())
}

fn opt_i64(v: Option<&Value>, key: &str, default: i64) -> i64 {
    v.and_then(|x| x.get(key)).and_then(|x| x.as_i64()).unwrap_or(default)
}

fn opt_f64(v: Option<&Value>, key: &str) -> Option<f64> {
    v.and_then(|x| x.get(key)).and_then(|x| x.as_f64())
}

/// Mảng JSON trực tiếp (không qua key) — tối đa `n` phần tử đầu.
fn as_arr_n<'a>(v: Option<&'a Value>, n: usize) -> &'a [Value] {
    let a = v
        .and_then(|x| x.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    &a[..a.len().min(n)]
}

// ---------------------------------------------------------------------------
// MONITORING — core/canvas/monitoring.js (renderStatsCard / renderJobsCard)
// ---------------------------------------------------------------------------

/// Header monitoring: "JOHN TRAN / SYSTEM MONITOR" + tiêu đề + phụ + meta phải.
fn mon_header(pm: &mut Pixmap, fonts: &Fonts, title: &str, subtitle: &str, meta: &str, pal: &Palette, tc: &RandomTextColors) {
    let pad = s(28.0);
    crate::theme::label(pm, fonts, "JOHN TRAN  /  SYSTEM MONITOR", pad, s(30.0), s(10.0), tc.accent, "left");
    draw_text_shadowed(pm, fonts, title, pad, s(61.0), s(26.0), true, &pal.ink);
    draw_text(pm, fonts, subtitle, pad, s(82.0), s(11.0), false, &pal.mute);
    draw_text_right_max(pm, fonts, meta, WIDTH as f32 - pad, s(36.0), s(250.0), s(11.0), true, &tc.accent);
}

/// 1 ô metric monitoring.js: panel H=82, nhãn + giá trị lớn + ghi chú.
fn mon_metric(pm: &mut Pixmap, fonts: &Fonts, x: f32, y: f32, w: f32, label_txt: &str, value: &str, note: &str, color: &Rgba) {
    panel_aurora(pm, x, y, w, s(82.0), s(12.0), None);
    draw_text(pm, fonts, label_txt, x + s(13.0), y + s(22.0), s(9.0), true, &Rgba::from_hex("#a9bfd8", 1.0));
    draw_text_max(pm, fonts, value, x + s(13.0), y + s(51.0), w - s(26.0), s(23.0), true, color);
    draw_text_max(pm, fonts, note, x + s(13.0), y + s(69.0), w - s(26.0), s(9.0), false, &Rgba::from_hex("#a9bfd8", 1.0));
}

/// Port JS sectionHeight(n, rowH): S(42 + max(1,n)*rowH + 13).
fn mon_section_height(n: usize, row_h: f32) -> f32 {
    s(42.0 + (n.max(1) as f32) * row_h + 13.0)
}

/// Section danh sách (hàng 27px, divider, caption phải) — JS listSection.
fn mon_list_section(
    pm: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    rows: &[(String, String)],
    caption: &str,
    empty: &str,
) -> f32 {
    let h = mon_section_height(rows.len(), 27.0);
    panel_aurora(pm, x, y, w, h, s(12.0), None);
    draw_text(pm, fonts, title, x + s(15.0), y + s(25.0), s(10.0), true, &Rgba::from_hex("#62dcff", 1.0));
    if !caption.is_empty() {
        draw_text_right_max(pm, fonts, caption, x + w - s(15.0), y + s(25.0), w * 0.42, s(8.5), false, &Rgba::from_hex("#a9bfd8", 1.0));
    }
    let items: Vec<(String, String)> = if rows.is_empty() {
        vec![(empty.to_string(), "—".to_string())]
    } else {
        rows.to_vec()
    };
    for (i, (left, right)) in items.iter().enumerate() {
        let yy = y + s(49.0 + i as f32 * 27.0);
        if i > 0 {
            hline(pm, x + s(14.0), x + w - s(14.0), yy - s(17.0));
        }
        draw_text_max(pm, fonts, left, x + s(16.0), yy, w - s(150.0), s(11.0), false, &Rgba::from_hex("#f4f9ff", 1.0));
        if !right.is_empty() {
            draw_text_right_max(pm, fonts, right, x + w - s(15.0), yy, s(126.0), s(9.0), false, &Rgba::from_hex("#a9bfd8", 1.0));
        }
    }
    h
}

/// Section gọn (hàng 26px, không divider) — JS compactSection.
fn mon_compact_section(
    pm: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    rows: &[(String, String)],
) -> f32 {
    let h = mon_section_height(rows.len(), 26.0);
    panel_aurora(pm, x, y, w, h, s(12.0), None);
    draw_text_max(pm, fonts, title, x + s(13.0), y + s(25.0), w - s(26.0), s(9.0), true, &Rgba::from_hex("#62dcff", 1.0));
    let items: Vec<(String, String)> = if rows.is_empty() {
        vec![("Chưa đủ dữ liệu".to_string(), String::new())]
    } else {
        rows.to_vec()
    };
    for (i, (left, right)) in items.iter().enumerate() {
        let yy = y + s(49.0 + i as f32 * 26.0);
        draw_text_max(pm, fonts, left, x + s(13.0), yy, w - s(112.0), s(9.0), false, &Rgba::from_hex("#f4f9ff", 1.0));
        if !right.is_empty() {
            draw_text_right_max(pm, fonts, right, x + w - s(13.0), yy, s(96.0), s(8.0), false, &Rgba::from_hex("#a9bfd8", 1.0));
        }
    }
    h
}

struct CacheItem {
    name: String,
    size: i64,
    max: i64,
    hit_rate: Option<f64>,
}

fn parse_caches(v: &[Value]) -> Vec<CacheItem> {
    v.iter()
        .map(|c| CacheItem {
            name: get_str(c, "name").unwrap_or("Cache").to_string(),
            size: get_i64(c, "size", 0),
            max: get_i64(c, "max", 0),
            hit_rate: get_f64_opt(c, "hitRate"),
        })
        .collect()
}

/// Lưới cache 2 cột — JS cacheGrid.
fn mon_cache_grid(
    pm: &mut Pixmap,
    fonts: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    items: &[CacheItem],
    title: &str,
) -> f32 {
    let row_count = ((items.len() as f32 / 2.0).ceil() as usize).max(1);
    let h = s(42.0 + row_count as f32 * 39.0 + 13.0);
    panel_aurora(pm, x, y, w, h, s(12.0), None);
    draw_text(pm, fonts, title, x + s(15.0), y + s(25.0), s(10.0), true, &Rgba::from_hex("#62dcff", 1.0));
    let rows: Vec<&CacheItem> = if items.is_empty() {
        vec![]
    } else {
        items.iter().collect()
    };
    let fallback = CacheItem { name: "Cache".to_string(), size: 0, max: 0, hit_rate: Some(0.0) };
    let rows: Vec<&CacheItem> = if rows.is_empty() { vec![&fallback] } else { rows };
    for (i, item) in rows.iter().enumerate() {
        let col = i % 2;
        let row = i / 2;
        let cw = (w - s(42.0)) / 2.0;
        let cx = x + s(14.0) + col as f32 * (cw + s(12.0));
        let cy = y + s(36.0) + row as f32 * s(39.0);
        fill_rounded_rect(pm, cx, cy, cw, s(32.0), s(7.0), &Rgba(255, 255, 255, 0.045));
        draw_text_max(pm, fonts, &item.name, cx + s(8.0), cy + s(13.0), cw - s(16.0), s(8.5), true, &Rgba::from_hex("#f4f9ff", 1.0));
        let detail = format!("{}/{} · {}", item.size, item.max, mon_percent(item.hit_rate));
        draw_text_max(pm, fonts, &detail, cx + s(8.0), cy + s(26.0), cw - s(16.0), s(8.0), false, &Rgba::from_hex("#a9bfd8", 1.0));
    }
    h
}

/// Footer monitoring — JS footer(): panel H=31 + nhãn trái.
fn mon_footer(pm: &mut Pixmap, fonts: &Fonts, y: f32, label_txt: &str) {
    let pad = s(28.0);
    panel_aurora(pm, pad, y, WIDTH as f32 - pad * 2.0, s(31.0), s(12.0), None);
    draw_text_max(pm, fonts, label_txt, pad + s(12.0), y + s(20.0), WIDTH as f32 - pad * 2.0 - s(24.0), s(8.5), false, &Rgba::from_hex("#a9bfd8", 1.0));
}

/// "P95 {ms}" cho 1 lệnh trong danh sách độ trễ — JS `v.command` + P95.
fn cmd_latency_rows(arr: &[Value], prefix: &str) -> Vec<(String, String)> {
    arr.iter()
        .map(|v| {
            let cmd = get_str(v, "command").unwrap_or("");
            (
                format!("{prefix}{cmd}"),
                format!("P95 {}", mon_ms(get_f64_opt(v, "p95Ms"))),
            )
        })
        .collect()
}

/// Thẻ stats — JS monitoring.js renderStatsCard.
/// Spec: đúng shape `stats_spec` của commands (daily/latency/
 /// firstResponse*/eventLoop/topCommands/slowCommands/slowHandlers/
 /// caches/uptime). Thiếu dữ liệu → "Chưa có dữ liệu"/"Chưa đủ mẫu" như JS.
fn render_stats(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let daily = spec.get("daily");
    let latency = spec.get("latency");

    let top: Vec<(String, String)> = get_arr(spec, "topCommands")
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, v)| {
            let a = v.as_array();
            let name = a.and_then(|x| x.first()).and_then(|x| x.as_str()).unwrap_or("");
            let count = a.and_then(|x| x.get(1)).and_then(|x| x.as_i64()).unwrap_or(0);
            (format!("{}. {name}", i + 1), format!("{count} lần"))
        })
        .collect();
    let slow = cmd_latency_rows(as_arr_n(spec.get("slowCommands"), 5), "");
    let handlers = cmd_latency_rows(as_arr_n(spec.get("slowHandlers"), 5), "");

    // Hàng chẩn đoán "NHẬN TIN → PHẢN HỒI".
    let fr = spec.get("firstResponse");
    let frs = spec.get("firstResponseStart");
    let mda = spec.get("messageDeliveryAge");
    let ev = spec.get("eventLoop");
    let mut listener_rows: Vec<(String, String)> = vec![
        (
            "Receive → send start".to_string(),
            match opt_f64(frs, "p95Ms") {
                Some(_) => format!("P95 {}", mon_ms(opt_f64(frs, "p95Ms"))),
                None => "Chưa đủ mẫu".to_string(),
            },
        ),
        (
            "Receive → response done".to_string(),
            match opt_f64(fr, "p95Ms") {
                Some(_) => format!("P95 {}", mon_ms(opt_f64(fr, "p95Ms"))),
                None => "Chưa đủ mẫu".to_string(),
            },
        ),
        (
            "Zalo message age on arrival".to_string(),
            match opt_f64(mda, "p95Ms") {
                Some(_) => format!("P95 {}", mon_ms(opt_f64(mda, "p95Ms"))),
                None => "Chưa đủ mẫu".to_string(),
            },
        ),
        (
            "Event loop".to_string(),
            match (opt_f64(ev, "p95Ms"), opt_f64(ev, "p99Ms")) {
                (Some(p95), Some(p99)) => format!("P95 {} · P99 {}", mon_ms(Some(p95)), mon_ms(Some(p99))),
                _ => "Chưa đủ mẫu".to_string(),
            },
        ),
    ];
    listener_rows.extend(cmd_latency_rows(as_arr_n(spec.get("listenerStages"), 2), "Stage "));
    listener_rows.extend(cmd_latency_rows(as_arr_n(spec.get("firstResponseStartByCommand"), 3), "Start /"));
    let mut api_rows: Vec<(String, String)> = vec![];
    api_rows.extend(cmd_latency_rows(as_arr_n(spec.get("apiCalls"), 3), "API "));
    api_rows.extend(cmd_latency_rows(as_arr_n(spec.get("sdkPhases"), 3), "SDK "));
    api_rows.extend(cmd_latency_rows(as_arr_n(spec.get("firstResponseByCommand"), 3), "Done /"));
    let caches = parse_caches(as_arr_n(spec.get("caches"), 10));

    let top_h = mon_section_height(top.len(), 27.0);
    let slow_h = mon_section_height(slow.len().max(handlers.len()), 26.0);
    let diag_h = mon_section_height(listener_rows.len().max(api_rows.len()), 26.0);
    let cache_h = s(42.0 + ((caches.len() as f32 / 2.0).ceil() as usize).max(1) as f32 * 39.0 + 13.0);
    let mut y = 96.0f32;
    let metric_y = y;
    y += 95.0;
    let activity_y = y;
    y += 62.0;
    let top_y = y;
    y += top_h + 12.0;
    let slow_y = y;
    y += slow_h + 12.0;
    let diag_y = y;
    y += diag_h + 12.0;
    let cache_y = y;
    y += cache_h + 42.0;
    let h = s(y) as u32;

    let mut pm = new_pixmap(w, h);
    paint_aurora_background_nocache(&mut pm, w, h);
    let day = opt_str(daily, "day").unwrap_or("N/A");
    let uptime = get_str(spec, "uptime").unwrap_or("N/A");
    let count = opt_i64(latency, "count", 0);
    mon_header(
        &mut pm,
        &fonts,
        "THỐNG KÊ HOẠT ĐỘNG",
        &format!("Ngày {day}  ·  Uptime {uptime}"),
        &format!("{count} MẪU"),
        &pal,
        &tc,
    );
    let pad = s(28.0);
    let gap = s(9.0);
    let cw = (w as f32 - pad * 2.0 - gap * 2.0) / 3.0;
    mon_metric(
        &mut pm,
        &fonts,
        pad,
        s(metric_y),
        cw,
        "TỔNG LỆNH",
        &opt_i64(daily, "commands", 0).to_string(),
        &format!("Lỗi {}", opt_i64(daily, "errors", 0)),
        &pal.ink,
    );
    mon_metric(
        &mut pm,
        &fonts,
        pad + cw + gap,
        s(metric_y),
        cw,
        "ĐỘ TRỄ P95",
        &mon_ms(opt_f64(latency, "p95Ms")),
        &format!("P50 {}", mon_ms(opt_f64(latency, "p50Ms"))),
        &tc.accent,
    );
    mon_metric(
        &mut pm,
        &fonts,
        pad + (cw + gap) * 2.0,
        s(metric_y),
        cw,
        "LỆNH GẦN NHẤT",
        &mon_ms(opt_f64(latency, "lastMs")),
        &format!("TB {}", mon_ms(opt_f64(latency, "avgMs"))),
        &pal.ink,
    );
    let full = w as f32 - pad * 2.0;
    panel_aurora(&mut pm, pad, s(activity_y), full, s(49.0), s(12.0), None);
    for (i, (label_txt, val)) in [
        ("NHẠC TÌM", opt_i64(daily, "musicSearch", 0)),
        ("NHẠC TẢI", opt_i64(daily, "musicDownload", 0)),
        ("AI", opt_i64(daily, "aiRequests", 0)),
        ("TTS", opt_i64(daily, "ttsRequests", 0)),
    ]
    .iter()
    .enumerate()
    {
        let x = pad + i as f32 * full / 4.0;
        draw_text(&mut pm, &fonts, label_txt, x + s(12.0), s(activity_y + 19.0), s(8.0), true, &pal.mute);
        draw_text(&mut pm, &fonts, &val.to_string(), x + s(12.0), s(activity_y + 38.0), s(13.0), true, &pal.ink);
    }
    mon_list_section(&mut pm, &fonts, pad, s(top_y), full, "TOP LỆNH", &top, "TẦN SUẤT SỬ DỤNG", "Chưa có dữ liệu");
    let half = (full - s(10.0)) / 2.0;
    mon_compact_section(&mut pm, &fonts, pad, s(slow_y), half, "LỆNH CHẬM · TOÀN BỘ", &slow);
    mon_compact_section(&mut pm, &fonts, pad + half + s(10.0), s(slow_y), half, "HANDLER · COMMAND.RUN", &handlers);
    mon_compact_section(&mut pm, &fonts, pad, s(diag_y), half, "NHẬN TIN → PHẢN HỒI", &listener_rows);
    mon_compact_section(&mut pm, &fonts, pad + half + s(10.0), s(diag_y), half, "THỜI GIAN API ZALO", &api_rows);
    mon_cache_grid(&mut pm, &fonts, pad, s(cache_y), full, &caches, "HIỆU SUẤT CACHE");
    mon_footer(&mut pm, &fonts, s(y - 34.0), &format!("JOHNTRAN  ·  LIVE METRICS  ·  {count} mẫu độ trễ"));
    pm
}

/// Một lane của job queue — đúng field JS đọc trong formatLane.
struct LaneStat {
    name: String,
    active: i64,
    pending: i64,
    concurrency: i64,
    max_pending: i64,
    completed: i64,
    failed: i64,
    retried: i64,
    rejected: i64,
    avg_wait_ms: f64,
    avg_run_ms: f64,
    max_wait_ms: f64,
}

fn parse_lane(v: &Value) -> LaneStat {
    LaneStat {
        name: get_str(v, "name").unwrap_or("").to_string(),
        active: get_i64(v, "active", 0),
        pending: get_i64(v, "pending", 0),
        concurrency: get_i64(v, "concurrency", 0),
        max_pending: get_i64(v, "maxPending", 0),
        completed: get_i64(v, "completed", 0),
        failed: get_i64(v, "failed", 0),
        retried: get_i64(v, "retried", 0),
        rejected: get_i64(v, "rejected", 0),
        avg_wait_ms: get_f64(v, "avgWaitMs", 0.0),
        avg_run_ms: get_f64(v, "avgRunMs", 0.0),
        max_wait_ms: get_f64(v, "maxWaitMs", 0.0),
    }
}

/// Thẻ jobs — JS monitoring.js renderJobsCard.
/// Spec: đúng shape `jobs_spec` của commands (global/lanes/workers/
 /// caches/media/memory/uptime). Thiếu dữ liệu → hàng trống như JS.
fn render_jobs(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let global = parse_lane(spec.get("global").unwrap_or(&Value::Null));
    let lanes: Vec<LaneStat> = get_arr(spec, "lanes").iter().take(12).map(parse_lane).collect();
    let workers = get_arr(spec, "workers");
    let workers: &[Value] = &workers[..workers.len().min(8)];
    let caches = parse_caches(as_arr_n(spec.get("caches"), 10));
    let media = spec.get("media");
    let memory = spec.get("memory");

    let lane_rows = lanes.len().max(1);
    let worker_rows = workers.len().max(1);
    let queue_h = s(42.0 + lane_rows as f32 * 52.0 + 13.0);
    let worker_h = s(42.0 + worker_rows as f32 * 34.0 + 13.0);
    let cache_h = s(42.0 + ((caches.len() as f32 / 2.0).ceil() as usize).max(1) as f32 * 39.0 + 13.0);
    let mut y = 96.0f32;
    let metric_y = y;
    y += 95.0;
    let queue_y = y;
    y += queue_h + 12.0;
    let worker_y = y;
    y += worker_h + 12.0;
    let cache_y = y;
    y += cache_h + 12.0;
    let media_y = y;
    y += 58.0;
    let memory_y = y;
    y += 88.0;
    // Pipeline timing: tối đa 8 chặng + 3 lệnh gần nhất (rỗng thì 1
    // dòng "Chưa có dữ liệu"). Chiều cao tính trước để thẻ dài thêm
    // đúng phần này, footer vẫn nằm cuối.
    let pipeline = get_arr(spec, "pipeline");
    let pipeline_recent = get_arr(spec, "pipelineRecent");
    let pipe_rows = (pipeline.len().min(8) + pipeline_recent.len().min(3)).max(1);
    let pipe_y = y;
    let pipe_h = s(42.0 + pipe_rows as f32 * 20.0 + 13.0);
    y += pipe_h + 12.0;
    let h = s(y) as u32;

    let mut pm = new_pixmap(w, h);
    paint_aurora_background_nocache(&mut pm, w, h);
    let uptime = get_str(spec, "uptime").unwrap_or("LIVE");
    mon_header(&mut pm, &fonts, "SPEED ENGINE", "Trạng thái hàng đợi, worker và bộ nhớ", uptime, &pal, &tc);
    let pad = s(28.0);
    let gap = s(9.0);
    let cw = (w as f32 - pad * 2.0 - gap * 2.0) / 3.0;
    mon_metric(
        &mut pm,
        &fonts,
        pad,
        s(metric_y),
        cw,
        "ĐANG CHẠY",
        &format!("{}/{}", global.active, global.concurrency),
        "Tác vụ đồng thời",
        &pal.ink,
    );
    mon_metric(
        &mut pm,
        &fonts,
        pad + cw + gap,
        s(metric_y),
        cw,
        "ĐANG CHỜ",
        &format!("{}/{}", global.pending, global.max_pending),
        "Tác vụ trong queue",
        &tc.accent,
    );
    let rss = opt_f64(memory, "rssMb").unwrap_or(0.0);
    let heap = opt_f64(memory, "heapMb").unwrap_or(0.0);
    mon_metric(
        &mut pm,
        &fonts,
        pad + (cw + gap) * 2.0,
        s(metric_y),
        cw,
        "RAM / HEAP",
        &format!("{rss:.1} MB"),
        &format!("Heap {heap:.1} MB"),
        &pal.ink,
    );
    let full = w as f32 - pad * 2.0;
    // Hàng đợi tác vụ.
    panel_aurora(&mut pm, pad, s(queue_y), full, queue_h, s(12.0), None);
    draw_text(&mut pm, &fonts, "HÀNG ĐỢI TÁC VỤ", pad + s(15.0), s(queue_y + 25.0), s(10.0), true, &tc.accent);
    if lanes.is_empty() {
        let yy = queue_y + 49.0;
        draw_text(&mut pm, &fonts, "Chưa có tác vụ nào được đưa vào queue", pad + s(16.0), s(yy), s(10.0), true, &pal.ink);
        draw_text(&mut pm, &fonts, "Queue sẽ xuất hiện khi có tác vụ đầu tiên", pad + s(16.0), s(yy + 15.0), s(8.0), false, &pal.mute);
    } else {
        for (i, lane) in lanes.iter().enumerate() {
            let yy = queue_y + 49.0 + i as f32 * 52.0;
            if i > 0 {
                hline(&mut pm, pad + s(14.0), w as f32 - pad - s(14.0), s(yy - 18.0));
            }
            draw_text_max(&mut pm, &fonts, &lane.name, pad + s(16.0), s(yy), full * 0.42, s(10.0), true, &pal.ink);
            let state = format!("{}/{} chạy  ·  {}/{} chờ", lane.active, lane.concurrency, lane.pending, lane.max_pending);
            draw_text_right_max(&mut pm, &fonts, &state, w as f32 - pad - s(16.0), s(yy), full * 0.5, s(9.0), true, &tc.accent);
            let detail = format!("Xong {}  ·  Lỗi {}  ·  Retry {}  ·  Từ chối {}", lane.completed, lane.failed, lane.retried, lane.rejected);
            draw_text_max(&mut pm, &fonts, &detail, pad + s(16.0), s(yy + 15.0), full - s(32.0), s(8.0), false, &pal.mute);
            let timing = format!("Chờ TB {:.1} ms  ·  Xử lý TB {:.1} ms  ·  Max chờ {:.1} ms", lane.avg_wait_ms, lane.avg_run_ms, lane.max_wait_ms);
            draw_text_max(&mut pm, &fonts, &timing, pad + s(16.0), s(yy + 28.0), full - s(32.0), s(8.0), false, &tc.accent);
        }
    }
    // Worker pool.
    panel_aurora(&mut pm, pad, s(worker_y), full, worker_h, s(12.0), None);
    draw_text(&mut pm, &fonts, "WORKER POOL", pad + s(15.0), s(worker_y + 25.0), s(10.0), true, &tc.accent);
    if workers.is_empty() {
        let yy = worker_y + 49.0;
        draw_text(&mut pm, &fonts, "Worker chưa được khởi tạo", pad + s(16.0), s(yy), s(9.5), true, &pal.ink);
    } else {
        for (i, pool) in workers.iter().enumerate() {
            let yy = worker_y + 49.0 + i as f32 * 34.0;
            if i > 0 {
                hline(&mut pm, pad + s(14.0), w as f32 - pad - s(14.0), s(yy - 16.0));
            }
            let name = get_str(pool, "name").unwrap_or("");
            draw_text_max(&mut pm, &fonts, name, pad + s(16.0), s(yy), full * 0.42, s(9.5), true, &pal.ink);
            let state = format!(
                "{}/{} bận  ·  {}/{} chờ  ·  lỗi {}",
                get_i64(pool, "busy", 0),
                get_i64(pool, "workers", 0),
                get_i64(pool, "pending", 0),
                get_i64(pool, "maxPending", 0),
                get_i64(pool, "failed", 0)
            );
            draw_text_right_max(&mut pm, &fonts, &state, w as f32 - pad - s(16.0), s(yy), full * 0.52, s(8.5), false, &pal.mute);
        }
    }
    mon_cache_grid(&mut pm, &fonts, pad, s(cache_y), full, &caches, "CACHE");
    // Media cache.
    panel_aurora(&mut pm, pad, s(media_y), full, s(48.0), s(12.0), None);
    draw_text(&mut pm, &fonts, "MEDIA CACHE", pad + s(14.0), s(media_y + 18.0), s(8.0), true, &pal.mute);
    let r2 = media
        .and_then(|m| m.get("r2Configured"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let media_txt = format!(
        "{} file local  ·  {} hit  ·  {} lần ghi  ·  R2 {}",
        opt_i64(media, "localFiles", 0),
        mon_percent(opt_f64(media, "hitRate")),
        opt_i64(media, "uploads", 0),
        if r2 { "đã bật" } else { "local-only" }
    );
    draw_text_max(&mut pm, &fonts, &media_txt, pad + s(14.0), s(media_y + 36.0), full - s(28.0), s(9.5), false, &pal.ink);
    // Bộ nhớ.
    panel_aurora(&mut pm, pad, s(memory_y), full, s(48.0), s(12.0), None);
    draw_text(&mut pm, &fonts, &format!("RAM {rss:.1} MB  ·  Heap {heap:.1} MB"), pad + s(14.0), s(memory_y + 20.0), s(10.0), true, &pal.ink);
    draw_text_max(
        &mut pm,
        &fonts,
        "Retry chỉ chạy với tác vụ an toàn; bot không tự gửi lại tin nhắn Zalo.",
        pad + s(14.0),
        s(memory_y + 37.0),
        full - s(28.0),
        s(8.0),
        false,
        &pal.mute,
    );
    // Pipeline timing — số liệu thật từ Metrics (xem jobs_spec):
    // TB/P95/gần nhất từng chặng + breakdown vài lệnh gần nhất.
    panel_aurora(&mut pm, pad, s(pipe_y), full, pipe_h, s(12.0), None);
    draw_text(&mut pm, &fonts, "PIPELINE — NHẬN → ROUTE → HANDLER → VẼ → GỬI", pad + s(15.0), s(pipe_y + 25.0), s(10.0), true, &tc.accent);
    if pipeline.is_empty() {
        let yy = pipe_y + 49.0;
        draw_text(&mut pm, &fonts, "Chưa có dữ liệu timing — chạy vài lệnh rồi xem lại", pad + s(16.0), s(yy), s(9.5), true, &pal.ink);
    } else {
        let mut row = 0usize;
        for item in pipeline.iter().take(8) {
            let yy = pipe_y + 49.0 + row as f32 * 20.0;
            if row > 0 {
                hline(&mut pm, pad + s(14.0), w as f32 - pad - s(14.0), s(yy - 8.0));
            }
            let label = match get_str(item, "stage").unwrap_or("") {
                "recv" => "Nhận tin",
                "queue" => "Chờ queue",
                "route" => "Route",
                "handler" => "Handler",
                "render" => "Vẽ Canvas",
                "upload" => "Upload",
                "send" => "Gửi",
                "total" => "Tổng",
                other => other,
            };
            draw_text_max(&mut pm, &fonts, label, pad + s(16.0), s(yy), full * 0.28, s(9.0), true, &pal.ink);
            let nums = format!(
                "TB {:.0} ms · P95 {:.0} ms · gần nhất {:.0} ms ({} mẫu)",
                opt_f64(Some(item), "avgMs").unwrap_or(0.0),
                opt_f64(Some(item), "p95Ms").unwrap_or(0.0),
                opt_f64(Some(item), "lastMs").unwrap_or(0.0),
                get_i64(item, "count", 0)
            );
            draw_text_right_max(&mut pm, &fonts, &nums, w as f32 - pad - s(16.0), s(yy), full * 0.68, s(9.0), false, &tc.accent);
            row += 1;
        }
        for item in pipeline_recent.iter().take(3) {
            let yy = pipe_y + 49.0 + row as f32 * 20.0;
            if row > 0 {
                hline(&mut pm, pad + s(14.0), w as f32 - pad - s(14.0), s(yy - 8.0));
            }
            let line = format!(
                "/{}: tổng {} ms · vẽ {} · gửi {} · chờ {}",
                get_str(item, "command").unwrap_or(""),
                get_i64(item, "totalMs", 0),
                get_i64(item, "renderMs", 0),
                get_i64(item, "sendMs", 0),
                get_i64(item, "queueMs", 0)
            );
            draw_text_max(&mut pm, &fonts, &line, pad + s(16.0), s(yy), full - s(32.0), s(9.0), false, &pal.mute);
            row += 1;
        }
    }
    mon_footer(&mut pm, &fonts, s(y - 34.0), "JOHNTRAN  ·  SPEED ENGINE  ·  QUEUE SNAPSHOT");
    pm
}

// ---------------------------------------------------------------------------
// SETTINGS — core/canvas/settings.js (renderEventSettings / renderAdminCard)
// ---------------------------------------------------------------------------

/// Header settings: "JOHN TRAN / CONTROL CENTER" + tiêu đề + phụ + meta phải.
fn settings_header(pm: &mut Pixmap, fonts: &Fonts, title: &str, subtitle: &str, meta: &str, pal: &Palette, tc: &RandomTextColors) {
    let pad = s(28.0);
    crate::theme::label(pm, fonts, "JOHN TRAN  /  CONTROL CENTER", pad, s(30.0), s(10.0), tc.accent, "left");
    draw_text_shadowed(pm, fonts, title, pad, s(62.0), s(26.0), true, &pal.ink);
    draw_text(pm, fonts, subtitle, pad, s(83.0), s(11.0), false, &pal.mute);
    draw_text_right_max(pm, fonts, meta, WIDTH as f32 - pad, s(36.0), s(210.0), s(10.0), true, &tc.accent);
}

/// Thẻ events — JS settings.js renderEventSettings.
/// Spec: { type:"events", mode:"status"|"hosts", prefix,
///   events:[{key,label,enabled}], hosts:[String] }.
fn render_events(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let pad = s(28.0);
    let prefix = get_str(spec, "prefix").unwrap_or("/");

    if get_str(spec, "mode").unwrap_or("status") == "hosts" {
        let hosts: Vec<&str> = get_arr(spec, "hosts").iter().filter_map(|v| v.as_str()).collect();
        let rows = hosts.len().max(1);
        let body_h = s(182.0 + rows as f32 * 37.0);
        let mut pm = new_pixmap(w, body_h as u32);
        paint_aurora_background(&mut pm, w, body_h as u32);
        settings_header(&mut pm, &fonts, "HOST ĐƯỢC PHÉP", "Danh sách ngoại lệ cho bộ lọc Guard", &format!("{} HOST", hosts.len()), &pal, &tc);
        let x = pad;
        let y = s(105.0);
        let width = w as f32 - pad * 2.0;
        let panel_h = body_h - y - s(22.0);
        panel_aurora(&mut pm, x, y, width, panel_h, s(12.0), None);
        draw_text(&mut pm, &fonts, "DANH SÁCH AN TOÀN", x + s(16.0), y + s(27.0), s(10.0), true, &tc.accent);
        let shown: Vec<String> = if hosts.is_empty() {
            vec!["Chưa thêm host nào · bot dùng danh sách mặc định".to_string()]
        } else {
            hosts.iter().map(|h| h.to_string()).collect()
        };
        for (i, host) in shown.iter().enumerate() {
            let row_y = y + s(55.0 + i as f32 * 37.0);
            if i > 0 {
                hline(&mut pm, x + s(15.0), x + width - s(15.0), row_y - s(18.0));
            }
            let num = if hosts.is_empty() { "—".to_string() } else { format!("{:02}", i + 1) };
            draw_text(&mut pm, &fonts, &num, x + s(17.0), row_y, s(9.0), true, &tc.accent);
            draw_text_max(&mut pm, &fonts, host, x + s(49.0), row_y, width - s(80.0), s(11.0), false, &pal.ink);
        }
        draw_text_max(
            &mut pm,
            &fonts,
            &format!("Thêm host: {prefix}events guard allow <host>"),
            x + s(16.0),
            body_h - s(28.0),
            width - s(30.0),
            s(8.5),
            false,
            &pal.mute,
        );
        return pm;
    }

    // mode "status".
    let events = get_arr(spec, "events");
    let rows = events.len().max(1);
    let body_h = s(178.0 + rows as f32 * 68.0);
    let mut pm = new_pixmap(w, body_h as u32);
    paint_aurora_background(&mut pm, w, body_h as u32);
    settings_header(&mut pm, &fonts, "SỰ KIỆN NHÓM", "Trạng thái tự động trong nhóm hiện tại", &format!("{} MODULE", events.len()), &pal, &tc);
    let x = pad;
    let y = s(105.0);
    let width = w as f32 - pad * 2.0;
    let panel_h = body_h - y - s(22.0);
    panel_aurora(&mut pm, x, y, width, panel_h, s(12.0), None);
    draw_text(&mut pm, &fonts, "MODULE", x + s(16.0), y + s(28.0), s(9.0), true, &pal.mute);
    draw_text_right(&mut pm, &fonts, "TRẠNG THÁI", x + width - s(17.0), y + s(28.0), s(9.0), true, &pal.mute);
    let shown: Vec<(String, String, bool)> = if events.is_empty() {
        vec![("none".to_string(), "Chưa có sự kiện".to_string(), false)]
    } else {
        events
            .iter()
            .map(|e| {
                (
                    get_str(e, "key").unwrap_or("").to_string(),
                    get_str(e, "label").unwrap_or("").to_string(),
                    e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                )
            })
            .collect()
    };
    for (i, (key, label_txt, enabled)) in shown.iter().enumerate() {
        let row_y = y + s(67.0 + i as f32 * 62.0);
        if i > 0 {
            hline(&mut pm, x + s(15.0), x + width - s(15.0), row_y - s(29.0));
        }
        draw_text_max(&mut pm, &fonts, label_txt, x + s(17.0), row_y - s(4.0), width - s(190.0), s(12.0), true, &pal.ink);
        draw_text(&mut pm, &fonts, &format!("/{key}"), x + s(17.0), row_y + s(15.0), s(8.0), false, &pal.mute);
        let pill_w = s(108.0);
        let pill_h = s(27.0);
        let pill_x = x + width - s(17.0) - pill_w;
        let pill_y = row_y - s(19.0);
        let (fill, stroke, txt_color) = if *enabled {
            (Rgba(67, 190, 130, 0.17), Rgba::from_hex("#55c58b", 1.0), Rgba::from_hex("#7de0ab", 1.0))
        } else {
            (Rgba(204, 105, 105, 0.14), Rgba::from_hex("#d77e7e", 1.0), Rgba::from_hex("#ee9a9a", 1.0))
        };
        fill_rounded_rect(&mut pm, pill_x, pill_y, pill_w, pill_h, s(8.0), &fill);
        stroke_rounded_rect(&mut pm, pill_x, pill_y, pill_w, pill_h, s(8.0), &stroke, s(0.8).max(1.0));
        draw_text_centered(
            &mut pm,
            &fonts,
            if *enabled { "ĐANG BẬT" } else { "ĐANG TẮT" },
            pill_x + pill_w / 2.0,
            pill_y + s(18.0),
            s(8.5),
            true,
            &txt_color,
        );
    }
    draw_text_max(
        &mut pm,
        &fonts,
        &format!("Bật/tắt: {prefix}events <tên> on|off"),
        x + s(16.0),
        body_h - s(28.0),
        width - s(30.0),
        s(8.5),
        false,
        &pal.mute,
    );
    pm
}

/// Thẻ admin — JS settings.js renderAdminCard.
/// Spec: { type:"admin", title, subtitle, meta,
///   sections:[{title, items:[{name, uid}]}], footer }.
/// Section rỗng → 1 hàng "Không có dữ liệu" như JS.
fn render_admin(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let pad = s(28.0);
    let title = get_str(spec, "title").unwrap_or("QUẢN LÝ ADMIN");
    let subtitle = get_str(spec, "subtitle").unwrap_or("Quản trị và phân quyền bot");
    let meta = get_str(spec, "meta").unwrap_or("ADMIN CONTROL");
    let footer_txt = get_str(spec, "footer").unwrap_or("JOHNTRAN  ·  ADMIN CONTROL");

    let sections = get_arr(spec, "sections");
    let layouts: Vec<(String, Vec<(String, String)>, f32)> = sections
        .iter()
        .map(|sec| {
            let sec_title = get_str(sec, "title").unwrap_or("DANH SÁCH").to_string();
            let items: Vec<(String, String)> = {
                let raw = get_arr(sec, "items");
                if raw.is_empty() {
                    vec![("Không có dữ liệu".to_string(), String::new())]
                } else {
                    raw.iter()
                        .map(|it| {
                            (
                                get_str(it, "name").unwrap_or("Không rõ").to_string(),
                                get_str(it, "uid").unwrap_or("").to_string(),
                            )
                        })
                        .collect()
                }
            };
            let h = s(44.0 + items.len() as f32 * 43.0 + 13.0);
            (sec_title, items, h)
        })
        .collect();
    let mut y = s(105.0);
    let mut positions: Vec<f32> = vec![];
    for (_, _, h) in &layouts {
        positions.push(y);
        y += h + s(12.0);
    }
    let height = y + s(34.0);
    let mut pm = new_pixmap(w, height as u32);
    paint_aurora_background(&mut pm, w, height as u32);
    settings_header(&mut pm, &fonts, title, subtitle, meta, &pal, &tc);
    for (idx, (sec_title, items, sec_h)) in layouts.iter().enumerate() {
        let x = pad;
        let section_y = positions[idx];
        let width = w as f32 - pad * 2.0;
        panel_aurora(&mut pm, x, section_y, width, *sec_h, s(12.0), None);
        draw_text(&mut pm, &fonts, sec_title, x + s(15.0), section_y + s(26.0), s(10.0), true, &tc.accent);
        draw_text_right(
            &mut pm,
            &fonts,
            &format!("{:02} MỤC", items.len()),
            x + width - s(15.0),
            section_y + s(26.0),
            s(8.0),
            true,
            &pal.mute,
        );
        for (i, (name, uid)) in items.iter().enumerate() {
            let row_y = section_y + s(54.0 + i as f32 * 43.0);
            if i > 0 {
                hline(&mut pm, x + s(14.0), x + width - s(14.0), row_y - s(20.0));
            }
            draw_text(&mut pm, &fonts, &format!("{:02}", i + 1), x + s(16.0), row_y, s(8.0), true, &tc.accent);
            draw_text_max(&mut pm, &fonts, name, x + s(48.0), row_y, width - s(72.0), s(11.0), true, &pal.ink);
            if !uid.is_empty() {
                draw_text_max(&mut pm, &fonts, uid, x + s(48.0), row_y + s(15.0), width - s(72.0), s(8.5), false, &pal.mute);
            }
        }
    }
    let footer_y = height - s(32.0);
    panel_aurora(&mut pm, pad, footer_y, w as f32 - pad * 2.0, s(25.0), s(12.0), None);
    draw_text_max(&mut pm, &fonts, footer_txt, pad + s(12.0), footer_y + s(17.0), w as f32 - pad * 2.0 - s(24.0), s(8.0), false, &pal.mute);
    pm
}

// ---------------------------------------------------------------------------
// BOT GROUPS — core/canvas/botGroups.js (renderBotGroups)
// TOPCHAT — core/canvas/topchat.js (renderTopChat)
// ---------------------------------------------------------------------------

/// 1 ô nhóm trong thẻ bot-groups — JS drawGroupTile.
fn draw_group_tile(pm: &mut Pixmap, fonts: &Fonts, group: &Value, x: f32, y: f32, w: f32, h: f32, pal: &Palette) {
    panel_aurora(pm, x, y, w, h, s(11.0), None);
    let avatar_size = s(35.0);
    let name = get_str(group, "name").unwrap_or("Nhóm Zalo");
    let avatar = get_str(group, "avatar").filter(|a| !a.is_empty());
    draw_avatar(
        pm,
        fonts,
        x + s(11.0) + avatar_size / 2.0,
        y + (h - avatar_size) / 2.0 + avatar_size / 2.0,
        avatar_size,
        name,
        avatar,
    );
    let text_x = x + s(58.0);
    let text_w = w - s(104.0);
    draw_text_max(pm, fonts, name, text_x, y + s(25.0), text_w, s(13.0), true, &pal.ink);
    let members = get_i64(group, "totalMember", 0);
    let meta = if members > 0 {
        format!("{} thành viên", fmt_vi(members as u64))
    } else {
        format!("ID {}", get_str(group, "gid").unwrap_or(""))
    };
    draw_text_max(pm, fonts, &meta, text_x, y + s(43.0), text_w, s(9.0), false, &pal.mute);
    crate::theme::label(pm, fonts, "ON", x + w - s(12.0), y + s(24.0), s(9.0), pal.green, "right");
}

/// Thẻ bot-groups — JS botGroups.js renderBotGroups.
/// Spec: { type:"bot-groups", botName, botAvatar,
///   groups:[{gid,name,avatar,totalMember}], enabledCount, version }.
/// Avatar nhóm/bot là URL Zalo → monogram fallback (xem header file).
fn render_bot_groups(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let pad = s(25.0);
    let gap = s(9.0);
    let columns = 2usize;
    let groups = get_arr(spec, "groups");
    let rows = (groups.len() + columns - 1) / columns;
    let tile_h = s(57.0);
    let header_h = s(175.0);
    let row_gap = s(8.0);
    let list_h = if groups.is_empty() {
        s(105.0)
    } else {
        rows as f32 * tile_h + (rows as f32 - 1.0) * row_gap
    };
    let height = (header_h + list_h + s(66.0)).max(s(360.0)) as u32;
    let tile_w = (w as f32 - pad * 2.0 - gap) / columns as f32;
    let mut pm = new_pixmap(w, height);
    paint_aurora_background(&mut pm, w, height);
    let bot_name = get_str(spec, "botName").unwrap_or("JOHNTRAN");
    crate::theme::label(&mut pm, &fonts, "JOHNTRAN  /  GROUP CONTROL", pad, s(38.0), s(11.0), tc.accent, "left");
    let bot_avatar = get_str(spec, "botAvatar").filter(|a| !a.is_empty());
    draw_avatar(
        &mut pm,
        &fonts,
        w as f32 - pad - s(45.0) + s(21.0),
        s(48.0) + s(21.0),
        s(42.0),
        bot_name,
        bot_avatar,
    );
    draw_text_max(&mut pm, &fonts, "CÁC NHÓM ĐANG BẬT", pad, s(82.0), w as f32 - pad * 2.0 - s(58.0), s(29.0), true, &pal.ink);
    // Vạch accent phẳng dưới tiêu đề (TEMPLATE §5 — không gradient).
    fill_rect(&mut pm, pad, s(96.0), s(128.0), 3.0, pal.accent);
    draw_text_max(&mut pm, &fonts, bot_name, pad, s(121.0), w as f32 - pad * 2.0 - s(58.0), s(13.0), true, &pal.ink2);
    panel_aurora(&mut pm, pad, s(137.0), w as f32 - pad * 2.0, s(31.0), s(8.0), Some(pal.green));
    crate::theme::label(
        &mut pm,
        &fonts,
        &format!("{} NHÓM ĐANG CHO PHÉP BOT HOẠT ĐỘNG", groups.len()),
        pad + s(13.0),
        s(157.0),
        s(10.0),
        pal.green,
        "left",
    );
    let start_y = header_h;
    if groups.is_empty() {
        panel_aurora(&mut pm, pad, start_y, w as f32 - pad * 2.0, s(92.0), s(12.0), None);
        draw_text_centered(&mut pm, &fonts, "Chưa có nhóm nào đang bật", w as f32 / 2.0, start_y + s(42.0), s(17.0), true, &pal.ink2);
        draw_text_centered(&mut pm, &fonts, "Các nhóm đang OFF sẽ không xuất hiện trong danh sách.", w as f32 / 2.0, start_y + s(64.0), s(10.0), false, &pal.mute);
    } else {
        for (i, group) in groups.iter().enumerate() {
            let col = i % columns;
            let row = i / columns;
            let x = pad + col as f32 * (tile_w + gap);
            let y = start_y + row as f32 * (tile_h + row_gap);
            draw_group_tile(&mut pm, &fonts, group, x, y, tile_w, tile_h, &pal);
        }
    }
    crate::theme::label(&mut pm, &fonts, "JOHNTRAN  •  BOT GROUP STATUS", w as f32 - pad, height as f32 - s(31.0), s(9.0), pal.mute, "right");
    pm
}

/// Màu podium top 3 — JS topchat.js PODIUM.
const PODIUM: [&str; 3] = ["#f0c86d", "#b9c7d8", "#d89a72"];

/// 1 thẻ hạng topchat — JS drawRankCard (featured = top 3, còn lại = hàng).
fn draw_rank_card(pm: &mut Pixmap, fonts: &Fonts, item: &Value, rank: usize, x: f32, y: f32, w: f32, h: f32, featured: bool, pal: &Palette) {
    let accent = if featured {
        Rgba::from_hex(PODIUM[rank.min(2)], 1.0)
    } else if rank == 0 {
        Rgba::from_hex(PODIUM[0], 1.0)
    } else {
        pal.accent
    };
    panel_aurora(pm, x, y, w, h, if featured { s(16.0) } else { s(13.0) }, None);
    let name = get_str(item, "name").unwrap_or("Thành viên");
    let count = get_i64(item, "count", 0) as u64;
    let avatar = get_str(item, "avatar").filter(|a| !a.is_empty());
    if featured {
        let label_txt = match rank {
            0 => "DẪN ĐẦU",
            1 => "Á QUÂN",
            _ => "TOP 3",
        };
        crate::theme::label(pm, fonts, label_txt, x + s(16.0), y + s(23.0), s(9.0), accent, "left");
        draw_text_right(pm, fonts, &format!("{:02}", rank + 1), x + w - s(14.0), y + s(35.0), s(28.0), true, &accent);
        let av = s(52.0);
        let acx = x + s(15.0) + av / 2.0;
        let acy = y + s(38.0) + av / 2.0;
        draw_avatar(pm, fonts, acx, acy, av, name, avatar);
        stroke_circle(pm, acx, acy, av / 2.0 + s(2.0), &accent, s(2.0));
        draw_text_max(pm, fonts, name, x + s(79.0), y + s(61.0), w - s(96.0), s(14.0), true, &pal.ink);
        draw_text_max(pm, fonts, &format!("{} tin nhắn", fmt_vi(count)), x + s(79.0), y + s(84.0), w - s(96.0), s(11.0), false, &pal.ink2);
        fill_rounded_rect(pm, x + s(15.0), y + h - s(18.0), w - s(30.0), s(4.0), s(2.0), &accent.a(0.16));
        return;
    }
    let badge = s(35.0);
    fill_rounded_rect(pm, x + s(12.0), y + (h - badge) / 2.0, badge, badge, s(10.0), &Rgba(97, 216, 242, 0.13));
    draw_text_centered(pm, fonts, &format!("{:02}", rank + 1), x + s(12.0) + badge / 2.0, y + h / 2.0 + s(5.0), s(12.0), true, &accent);
    let av = s(39.0);
    let acx = x + s(60.0) + av / 2.0;
    let acy = y + (h - av) / 2.0 + av / 2.0;
    draw_avatar(pm, fonts, acx, acy, av, name, avatar);
    stroke_circle(pm, acx, acy, av / 2.0 + s(2.0), &accent, s(2.0));
    let text_x = x + s(111.0);
    draw_text_max(pm, fonts, name, text_x, y + s(30.0), w - s(195.0), s(13.0), true, &pal.ink);
    draw_text_max(pm, fonts, &format!("{} tin", fmt_vi(count)), text_x, y + s(49.0), w - s(195.0), s(10.0), false, &pal.mute);
    draw_text_right(pm, fonts, &format!("#{}", rank + 1), x + w - s(14.0), y + s(38.0), s(10.0), true, &accent);
}

/// Thẻ topchat — JS topchat.js renderTopChat.
/// Spec: { type:"topchat", title, subtitle, ranking:[{uid,name,avatar,count}],
///   totalMessages, totalMembers, emptyMessage }.
/// Avatar thành viên là URL Zalo → monogram fallback (xem header file).
fn render_topchat(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH;
    let pad = s(26.0);
    let gap = s(10.0);
    let head_h = s(132.0);
    let podium_h = s(126.0);
    let item_h = s(67.0);
    let item_gap = s(9.0);
    let columns = 2usize;
    let col_w = (w as f32 - pad * 2.0 - gap) / columns as f32;

    let rows = get_arr(spec, "ranking");
    let rows = &rows[..rows.len().min(10)];
    let featured = &rows[..rows.len().min(3)];
    let remaining = if rows.len() > 3 { &rows[3..] } else { &[][..] };
    let list_rows = (remaining.len() + columns - 1) / columns;
    let empty_h = if rows.is_empty() { s(140.0) } else { 0.0 };
    let list_h = if remaining.is_empty() {
        0.0
    } else {
        s(31.0) + list_rows as f32 * (item_h + item_gap)
    };
    let height = (head_h + if rows.is_empty() { empty_h } else { podium_h + s(20.0) + list_h } + s(48.0)) as u32;
    let mut pm = new_pixmap(w, height);
    paint_aurora_background(&mut pm, w, height);

    crate::theme::label(&mut pm, &fonts, "JOHNTRAN  /  GROUP LEADERBOARD", pad, s(30.0), s(10.0), tc.accent, "left");
    let title = get_str(spec, "title").unwrap_or("TOP CHAT HÔM NAY");
    draw_text_max(&mut pm, &fonts, title, pad, s(72.0), w as f32 - pad * 2.0, s(31.0), true, &pal.ink);
    let subtitle = get_str(spec, "subtitle").unwrap_or("BẢNG XẾP HẠNG HOẠT ĐỘNG TRONG NHÓM");
    draw_text_max(&mut pm, &fonts, subtitle, pad, s(98.0), w as f32 - pad * 2.0, s(11.0), false, &pal.ink2);
    let total: u64 = {
        let t = get_i64(spec, "totalMessages", 0);
        if t > 0 {
            t as u64
        } else {
            rows.iter().map(|r| get_i64(r, "count", 0) as u64).sum()
        }
    };
    let badge_w = s(145.0);
    fill_rounded_rect(&mut pm, w as f32 - pad - badge_w, s(110.0), badge_w, s(25.0), s(12.0), &Rgba(97, 216, 242, 0.12));
    crate::theme::draw_text_fit(
        &mut pm,
        &fonts,
        "JT-Bold",
        &format!("{} THÀNH VIÊN  ·  {} TIN", rows.len(), fmt_vi(total)),
        w as f32 - pad - badge_w / 2.0,
        s(127.0),
        s(8.5),
        tc.accent,
        "center",
        badge_w - s(10.0),
    );

    if featured.is_empty() {
        panel_aurora(&mut pm, pad, head_h, w as f32 - pad * 2.0, empty_h, s(16.0), None);
        crate::theme::label(&mut pm, &fonts, "CHƯA CÓ DỮ LIỆU", pad + s(18.0), head_h + s(32.0), s(10.0), pal.mute, "left");
        let empty_msg = get_str(spec, "emptyMessage").filter(|m| !m.is_empty()).unwrap_or("Nhóm chưa có tin nhắn đủ điều kiện để xếp hạng.");
        draw_text_max(&mut pm, &fonts, empty_msg, pad + s(18.0), head_h + s(68.0), w as f32 - pad * 2.0 - s(36.0), s(17.0), true, &pal.ink);
        draw_text_max(&mut pm, &fonts, "Bảng xếp hạng sẽ tự cập nhật khi có hoạt động mới.", pad + s(18.0), head_h + s(96.0), w as f32 - pad * 2.0 - s(36.0), s(11.0), false, &pal.ink2);
    } else {
        let cols = featured.len();
        let card_w = if cols == 1 {
            (w as f32 - pad * 2.0).min(s(390.0))
        } else {
            (w as f32 - pad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32
        };
        let total_w = cols as f32 * card_w + (cols as f32 - 1.0) * gap;
        let start_x = (w as f32 - total_w) / 2.0;
        for (i, item) in featured.iter().enumerate() {
            draw_rank_card(&mut pm, &fonts, item, i, start_x + i as f32 * (card_w + gap), head_h, card_w, podium_h, true, &pal);
        }
    }

    if !remaining.is_empty() {
        let label_y = head_h + podium_h + s(20.0);
        crate::theme::label(&mut pm, &fonts, "CÁC VỊ TRÍ TIẾP THEO", pad, label_y + s(15.0), s(10.0), pal.mute, "left");
        for (i, item) in remaining.iter().enumerate() {
            let col = i % columns;
            let row = i / columns;
            draw_rank_card(
                &mut pm,
                &fonts,
                item,
                i + 3,
                pad + col as f32 * (col_w + gap),
                label_y + s(30.0) + row as f32 * (item_h + item_gap),
                col_w,
                item_h,
                false,
                &pal,
            );
        }
    }

    draw_text_right(&mut pm, &fonts, "JOHNTRAN  •  TOP CHAT DAILY", w as f32 - pad, height as f32 - s(19.0), s(9.0), false, &pal.mute);
    pm
}

// ---------------------------------------------------------------------------
// GAME — core/canvas/{caro,sam,tlmn,ghepchu,noituGuide,playingCards}.js
// ---------------------------------------------------------------------------

/// Game-space px: JS dùng `scale = theme.WIDTH / 1080`, `px(v) = round(v*scale)`.
/// WIDTH = 750 → scale = 750/1080. Toàn bộ toạ độ game 1080-space qua hàm này.
fn gx(v: f32) -> f32 {
    (v * WIDTH as f32 / 1080.0).round()
}

/// ghepchu / noituGuide dùng khổ cố định 1280 trong JS; Rust vẽ ở WIDTH=750,
/// giữ nguyên tỉ lệ (scale 750/1280).
fn g1280(v: f32) -> f32 {
    (v * WIDTH as f32 / 1280.0).round()
}

/// Bảng màu bàn bài (brandTheme.js BRAND + BASE_PALETTE accent2).
struct CardPalette {
    panel0: Rgba,
    panel1: Rgba,
    bg0: Rgba,
    card1: Rgba,
    border: Rgba,
    card_border: Rgba,
    info_fill: Rgba,
    info_border: Rgba,
    accent2: Rgba,
    count_mute: Rgba,
}

fn card_palette() -> CardPalette {
    CardPalette {
        panel0: Rgba::from_hex("#102b4b", 1.0),
        panel1: Rgba::from_hex("#08182c", 1.0),
        bg0: Rgba::from_hex("#030914", 1.0),
        card1: Rgba::from_hex("#091a31", 1.0),
        border: Rgba(98, 220, 255, 0.54),
        card_border: Rgba(98, 220, 255, 0.36),
        info_fill: Rgba(98, 220, 255, 0.12),
        info_border: Rgba(98, 220, 255, 0.52),
        accent2: Rgba::from_hex("#a5edfa", 1.0),
        count_mute: Rgba::from_hex("#b9d1c5", 1.0),
    }
}

/// Định dạng số kiểu Mỹ ("5,000") — JS tlmn dùng cho cược `$`.
fn fmt_comma(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

/// Vẽ 1 đường polyline/đa giác đầy — dùng cho hình minh hoạ game.
fn fill_poly(pm: &mut Pixmap, pts: &[(f32, f32)], color: Rgba) {
    if pts.len() < 3 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for (x, y) in &pts[1..] {
        pb.line_to(*x, *y);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path(pm, &path, color);
    }
}

fn stroke_poly(pm: &mut Pixmap, pts: &[(f32, f32)], color: Rgba, width: f32, closed: bool) {
    if pts.len() < 2 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for (x, y) in &pts[1..] {
        pb.line_to(*x, *y);
    }
    if closed {
        pb.close();
    }
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, color, width);
    }
}

/// Fill 1 path bằng gradient tuyến tính (JS createLinearGradient).
fn fill_path_linear(
    pm: &mut Pixmap,
    path: &tiny_skia::Path,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    stops: &[(f32, Rgba)],
) {
    let sg = match LinearGradient::new(
        Point::from_xy(x0, y0),
        Point::from_xy(x1, y1),
        stops.iter().map(|(p, c)| GradientStop::new(*p, c.color())).collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(g) => g,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = sg;
    paint.anti_alias = true;
    pm.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Fill 1 ellipse bằng gradient tròn (JS createRadialGradient + ellipse clip).
fn fill_ellipse_radial(
    pm: &mut Pixmap,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    grad_cx: f32,
    grad_cy: f32,
    grad_r: f32,
    stops: &[(f32, Rgba)],
) {
    let path = match ellipse_path(cx, cy, rx, ry) {
        Some(p) => p,
        None => return,
    };
    let sg = match RadialGradient::new(
        Point::from_xy(grad_cx, grad_cy),
        Point::from_xy(grad_cx, grad_cy),
        grad_r.max(1.0),
        stops.iter().map(|(p, c)| GradientStop::new(*p, c.color())).collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        Some(g) => g,
        None => return,
    };
    let mut paint = Paint::default();
    paint.shader = sg;
    paint.anti_alias = true;
    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

// --- Lá bài (playingCards.js) ------------------------------------------------

/// Rank hiển thị: 11=J, 12=Q, 13=K, 14=A, 15=2 — JS playingCards.js.
fn card_rank_text(rank: i64) -> String {
    match rank {
        11 => "J".to_string(),
        12 => "Q".to_string(),
        13 => "K".to_string(),
        14 => "A".to_string(),
        15 => "2".to_string(),
        _ => rank.to_string(),
    }
}

/// (ký tự chất, màu) — JS playingCards.js SUITS: b ♠ / ch ♣ đen #17211e,
/// r ♦ / c ♥ đỏ #bd3442.
fn card_suit(card: &Value) -> (&'static str, Rgba) {
    match get_str(card, "suit").unwrap_or("") {
        "r" => ("♦", Rgba::from_hex("#bd3442", 1.0)),
        "c" => ("♥", Rgba::from_hex("#bd3442", 1.0)),
        "ch" => ("♣", Rgba::from_hex("#17211e", 1.0)),
        _ => ("♠", Rgba::from_hex("#17211e", 1.0)),
    }
}

/// Vẽ 1 lá bài — JS playingCards.js drawPlayingCard (x/y/w/h đã scale).
/// `index`: số thứ tự chọn (1-based) → badge góc dưới-trái; None = không badge.
#[allow(clippy::too_many_arguments)]
fn draw_playing_card(
    pm: &mut Pixmap,
    fonts: &Fonts,
    card: &Value,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    small: bool,
    premium: bool,
    selected: bool,
    index: Option<i64>,
) {
    let face = if premium {
        Rgba::from_hex("#fff9e9", 1.0)
    } else {
        Rgba::from_hex("#fffefa", 1.0)
    };
    let (stroke_color, stroke_w) = if selected {
        (Rgba::from_hex("#16b987", 1.0), gx(3.2))
    } else if premium {
        (Rgba::from_hex("#c8922c", 1.0), gx(2.5))
    } else {
        (Rgba::from_hex("#d7ded6", 1.0), gx(1.35))
    };
    fill_round_rect(pm, x, y, w, h, gx(9.0).max(4.0), face);
    stroke_round_rect(pm, x, y, w, h, gx(9.0).max(4.0), stroke_color, stroke_w);
    stroke_round_rect(pm, x + gx(3.0), y + gx(3.0), w - gx(6.0), h - gx(6.0), gx(7.0).max(3.0), Rgba(30, 55, 43, 0.08), gx(1.0));
    let (suit_ch, suit_color) = card_suit(card);
    let rank = card_rank_text(get_i64(card, "rank", 0));
    let rank_size = gx(if small { 27.0 } else { 33.0 });
    draw_text(pm, fonts, &rank, x + gx(8.0), y + gx(31.0), rank_size, true, &suit_color);
    let suit_size = gx(if small { 22.0 } else { 27.0 });
    draw_text(pm, fonts, suit_ch, x + gx(9.0), y + gx(54.0), suit_size, true, &suit_color);
    let pip_size = gx(if small { 43.0 } else { 55.0 });
    draw_text_centered(pm, fonts, suit_ch, x + w / 2.0, y + h * 0.68, pip_size, true, &suit_color);
    if selected {
        stroke_round_rect(pm, x + gx(3.0), y + gx(3.0), w - gx(6.0), h - gx(6.0), gx(7.0).max(3.0), Rgba::from_hex("#12b982", 1.0), gx(2.0));
    }
    if let Some(idx) = index {
        if idx > 0 {
            let badge_w = gx(27.0).min(w * 0.42);
            let badge_h = gx(23.0).min(h * 0.22);
            let bx = x + gx(5.0);
            let by = y + h - badge_h - gx(5.0);
            let badge_fill = if premium {
                Rgba::from_hex("#8b5a12", 1.0)
            } else if selected {
                Rgba::from_hex("#087a58", 1.0)
            } else {
                Rgba::from_hex("#153e31", 1.0)
            };
            let badge_stroke = if premium {
                Rgba::from_hex("#eec46a", 1.0)
            } else {
                Rgba::from_hex("#6ed9b4", 1.0)
            };
            fill_round_rect(pm, bx, by, badge_w, badge_h, gx(6.0), badge_fill);
            stroke_round_rect(pm, bx, by, badge_w, badge_h, gx(6.0), badge_stroke, gx(1.0));
            draw_text_centered(pm, fonts, &idx.to_string(), bx + badge_w / 2.0, by + badge_h * 0.73, gx(13.0), true, &Rgba::from_hex("#fffdf4", 1.0));
        }
    }
}

// --- Ghế ngồi (sam.js / tlmn.js drawSeat — chung) -----------------------------

/// Vị trí ghế theo số người — JS sam.js/tlmn.js seatLayout (1080-space).
/// 4 người: 2 ghế giữa + 2 ghế 2 bên; 3 người: 1 trên + 2 dưới; 2 người: trên/dưới.
fn seat_layout(count: usize, tlmn: bool) -> Vec<(f32, f32, f32, f32)> {
    if count >= 4 {
        let side_h = if tlmn { 100.0 } else { 96.0 };
        let side_y = if tlmn { 378.0 } else { 380.0 };
        vec![
            (370.0, 174.0, 340.0, 92.0),
            (22.0, side_y, 230.0, side_h),
            (370.0, 568.0, 340.0, 92.0),
            (828.0, side_y, 230.0, side_h),
        ]
    } else if count == 3 {
        vec![
            (370.0, 174.0, 340.0, 92.0),
            (105.0, 568.0, 320.0, 92.0),
            (655.0, 568.0, 320.0, 92.0),
        ]
    } else {
        vec![(370.0, 174.0, 340.0, 92.0), (370.0, 568.0, 340.0, 92.0)]
    }
}

/// Vẽ 1 ghế ngồi — JS sam.js/tlmn.js drawSeat (x/y/w/h đã scale).
/// `player`: None = ghế trống. Avatar luôn monogram (không tải HTTP).
#[allow(clippy::too_many_arguments)]
fn draw_game_seat(
    pm: &mut Pixmap,
    fonts: &Fonts,
    pal: &Palette,
    cp: &CardPalette,
    player: Option<&Value>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    index: usize,
    is_turn: bool,
    tlmn: bool,
) {
    let accent = pal.accent;
    let panel_fill = if is_turn {
        Rgba(17, 74, 115, 0.96)
    } else {
        Rgba(8, 22, 39, 0.94)
    };
    let panel_stroke = if is_turn { accent } else { cp.card_border };
    fill_round_rect(pm, x, y, w, h, gx(14.0), panel_fill);
    stroke_round_rect(pm, x, y, w, h, gx(14.0), panel_stroke, gx(1.5));
    let acx = x + gx(40.0);
    let acy = y + h / 2.0;
    let ar = gx(25.0);
    let av_fill = if is_turn {
        Rgba::from_hex("#14577f", 1.0)
    } else {
        Rgba::from_hex("#102b4b", 1.0)
    };
    fill_circle(pm, acx, acy, ar, &av_fill);
    let av_stroke = if is_turn { accent } else { cp.border };
    stroke_circle(pm, acx, acy, ar, &av_stroke, if is_turn { gx(3.5) } else { gx(2.0) });
    let Some(p) = player else {
        draw_text_centered(pm, fonts, "+", acx, acy + gx(8.0), gx(24.0), true, &pal.ink2);
        draw_text(pm, fonts, "GHẾ TRỐNG", x + gx(80.0), y + gx(36.0), gx(13.0), true, &pal.mute);
        if tlmn {
            draw_text_right(pm, fonts, "ĐANG MỞ", x + w - gx(16.0), y + gx(36.0), gx(10.0), true, &cp.accent2);
        }
        return;
    };
    let name = get_str(p, "name").unwrap_or("Người chơi");
    let is_ai = p.get("ai").and_then(|v| v.as_bool()).unwrap_or(false);
    let initial = if is_ai {
        "AI".to_string()
    } else {
        name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".to_string())
    };
    draw_text_centered(pm, fonts, &initial, acx, acy + gx(7.0), gx(21.0), true, &pal.ink);
    let name_w = w - gx(112.0);
    crate::theme::draw_text_max(pm, fonts, fam(true), name, x + gx(80.0), y + gx(36.0), gx(16.0), pal.ink, "left", Some(name_w));
    let hand_count = p.get("handCount").and_then(|v| v.as_i64());
    let count_text = match hand_count {
        Some(n) => format!("{n} LÁ"),
        None => "ĐANG CHỜ".to_string(),
    };
    let count_color = if is_turn {
        cp.accent2
    } else if tlmn {
        cp.count_mute
    } else {
        pal.ink2
    };
    draw_text(pm, fonts, &count_text, x + gx(80.0), y + gx(68.0), gx(12.0), true, &count_color);
    let place = get_i64(p, "place", 0);
    if is_turn {
        if tlmn && w < gx(260.0) {
            draw_text_right(pm, fonts, "▶ LƯỢT", x + w - gx(16.0), y + gx(68.0), gx(10.0), true, &pal.green);
        } else {
            let pill_x = x + w - gx(94.0);
            let pill_y = y + gx(22.0);
            fill_round_rect(pm, pill_x, pill_y, gx(76.0), gx(34.0), gx(10.0), Rgba::from_hex("#0d4d78", 1.0));
            stroke_round_rect(pm, pill_x, pill_y, gx(76.0), gx(34.0), gx(10.0), accent, gx(1.5));
            draw_text_centered(pm, fonts, "LƯỢT", pill_x + gx(38.0), pill_y + gx(24.0), gx(11.0), true, &pal.ink);
        }
    } else if place > 0 {
        draw_text_right(pm, fonts, &format!("HẠNG {place}"), x + w - gx(16.0), y + gx(48.0), gx(10.0), true, &cp.accent2);
    } else if tlmn {
        let label = if is_ai { "ĐỐI THỦ AI".to_string() } else { format!("NGƯỜI CHƠI {}", index + 1) };
        draw_text_right(pm, fonts, &label, x + w - gx(16.0), y + gx(48.0), gx(9.0), true, &pal.mute);
    } else {
        draw_text_right(pm, fonts, &format!("NGƯỜI CHƠI {}", index + 1), x + w - gx(16.0), y + gx(48.0), gx(9.0), true, &pal.mute);
    }
}

// --- Bàn bài (sam.js / tlmn.js renderTable — chung) ---------------------------

#[derive(Clone, Copy, PartialEq)]
enum CardGame {
    Sam,
    Tlmn,
}

/// Nhãn combo tối thiểu cho sam — JS dùng detectCombo (core/same.js) trên lá.
/// Chỉ phục vụ nhãn hiển thị; không phải logic luật đầy đủ.
fn sam_combo_type(cards: &[Value]) -> &'static str {
    if cards.len() == 1 {
        return "single";
    }
    let ranks: Vec<i64> = cards.iter().map(|c| get_i64(c, "rank", 0)).collect();
    if !ranks.is_empty() && ranks.iter().all(|&r| r == ranks[0]) {
        return match ranks.len() {
            2 => "pair",
            3 => "triple",
            _ => "fourKind",
        };
    }
    let mut s = ranks.clone();
    s.sort_unstable();
    let consecutive = s.len() >= 3 && s.windows(2).all(|w| w[1] == w[0] + 1);
    if consecutive {
        return "straight";
    }
    "fourKind"
}

fn sam_combo_label(cards: &[Value]) -> String {
    let t = sam_combo_type(cards);
    let mut label = match t {
        "single" => "LẺ".to_string(),
        "pair" => "ĐÔI".to_string(),
        "triple" => "SÁM".to_string(),
        "straight" => "SẢNH".to_string(),
        _ => "TỨ QUÝ".to_string(),
    };
    if t == "straight" {
        label.push_str(&format!(" • {} LÁ", cards.len()));
    }
    label
}

/// Nhãn combo tlmn — JS tlmn.js: type.toUpperCase() rồi replace theo thứ tự.
fn tlmn_combo_label(last_play: &Value) -> String {
    let raw = get_str(last_play, "type").unwrap_or("");
    let mut label = raw.to_uppercase();
    label = label
        .replace("PAIRRUN", "ĐÔI THÔNG")
        .replace("FOURKIND", "TỨ QUÝ")
        .replace("STRAIGHT", "SẢNH")
        .replace("SINGLE", "LẺ")
        .replace("PAIR", "ĐÔI")
        .replace("TRIPLE", "SÁM CÔ");
    if raw == "pairRun" {
        let n = get_arr(last_play, "cards").len();
        label.push_str(&format!(" {n} ĐÔI"));
    }
    label
}

fn render_card_table(pm: &mut Pixmap, fonts: &Fonts, pal: &Palette, cp: &CardPalette, game: CardGame, spec: &Value, tc: &RandomTextColors) {
    let tlmn = game == CardGame::Tlmn;
    let room = spec.get("room").cloned().unwrap_or(Value::Null);
    let players = get_arr(&room, "players");
    let n_players = players.len();
    let bet = get_i64(&room, "bet", if tlmn { 5000 } else { 300 });
    let room_id = get_str(&room, "id").unwrap_or("?");
    let (title, subtitle) = if tlmn {
        let mode = get_str(&room, "mode").unwrap_or("countCards");
        let practice = room.get("practice").and_then(|v| v.as_bool()).unwrap_or(false);
        let mode_text = if practice {
            "LUYỆN TẬP VS 3 AI"
        } else if mode == "ranking" {
            "NHẤT NHÌ BA BÉT"
        } else {
            "ĐẾM LÁ"
        };
        (
            "TIẾN LÊN MIỀN NAM".to_string(),
            format!("BÀN #{room_id} • CƯỢC {}$ • {mode_text}", fmt_comma(bet)),
        )
    } else {
        (
            "SÂM LỐC".to_string(),
            format!("BÀN #{room_id} • CƯỢC {} XU • {n_players}/4 NGƯỜI", fmt_vi(bet.max(0) as u64)),
        )
    };
    draw_text(pm, fonts, "JOHNTRAN / GAME TABLE", gx(58.0), gx(52.0), gx(12.0), true, &tc.accent);
    draw_text_centered(pm, fonts, &title, WIDTH as f32 / 2.0, gx(107.0), gx(if tlmn { 36.0 } else { 39.0 }), true, &pal.ink);
    draw_text_centered(pm, fonts, &subtitle, WIDTH as f32 / 2.0, gx(145.0), gx(13.0), false, &pal.ink2);

    // Ghế ngồi.
    let turn_uid = get_str(&room, "turnUid").unwrap_or("");
    let layout = seat_layout(n_players, tlmn);
    for (i, seat) in layout.iter().enumerate() {
        let player = players.get(i);
        let is_turn = player
            .and_then(|p| get_str(p, "uid"))
            .map(|u| u == turn_uid)
            .unwrap_or(false);
        draw_game_seat(
            pm,
            fonts,
            pal,
            cp,
            player,
            gx(seat.0),
            gx(seat.1),
            gx(seat.2),
            gx(seat.3),
            i,
            is_turn,
            tlmn,
        );
    }

    // Bàn ellipse (felt) — JS sam.js/tlmn.js renderTable.
    let table_x = gx(if n_players >= 4 { 254.0 } else { 174.0 });
    let table_y = gx(304.0);
    let table_w = WIDTH as f32 - table_x * 2.0;
    let table_h = gx(246.0);
    let tcx = WIDTH as f32 / 2.0;
    let tcy = table_y + table_h / 2.0;
    // Bóng đổ + viền ngoài.
    if let Some(shadow) = ellipse_path(tcx, tcy + gx(5.0), table_w * 0.49, table_h * 0.50) {
        fill_path(pm, &shadow, Rgba(0, 0, 0, 0.48));
        stroke_path(pm, &shadow, pal.accent, gx(6.0));
    }
    fill_ellipse_radial(
        pm,
        tcx,
        tcy,
        table_w * 0.47,
        table_h * 0.465,
        tcx,
        table_y + gx(42.0),
        table_w * 0.60,
        &[(0.0, cp.panel0), (0.58, cp.panel1), (1.0, cp.bg0)],
    );
    if let Some(felt) = ellipse_path(tcx, tcy, table_w * 0.47, table_h * 0.465) {
        stroke_path(pm, &felt, cp.border, gx(1.6));
    }
    // Pill "BÀI TRÊN BÀN".
    let pill_x = tcx - gx(75.0);
    let pill_y = table_y + gx(13.0);
    fill_round_rect(pm, pill_x, pill_y, gx(150.0), gx(28.0), gx(10.0), Rgba(5, 15, 29, 0.78));
    stroke_round_rect(pm, pill_x, pill_y, gx(150.0), gx(28.0), gx(10.0), cp.info_border, gx(1.0));
    draw_text_centered(pm, fonts, "BÀI TRÊN BÀN", tcx, table_y + gx(33.0), gx(12.0), true, &cp.accent2);

    // Bài vừa đánh / thông báo trống.
    let waiting = room.get("waiting").and_then(|v| v.as_bool()).unwrap_or(false);
    let last_play = room.get("lastPlay").cloned().unwrap_or(Value::Null);
    let last_cards = get_arr(&last_play, "cards");
    let played_count = get_i64(&room, "playedCount", 0);
    if !last_cards.is_empty() {
        let lp_name = get_str(&last_play, "name").unwrap_or("Người chơi");
        draw_text_centered(pm, fonts, &format!("{} VỪA ĐÁNH", lp_name.to_uppercase()), tcx, table_y + gx(65.0), gx(12.0), true, &pal.ink2);
        let max_show = if tlmn { 13 } else { 10 };
        let shown: Vec<&Value> = last_cards.iter().take(max_show).collect();
        let two_rows = shown.len() > 8;
        let columns = if two_rows { shown.len().div_ceil(2) } else { shown.len() };
        let gap = gx(5.0);
        let available = table_w - gx(62.0);
        let card_w = if two_rows {
            gx(58.0).min((available - gap * (columns as f32 - 1.0)) / columns as f32)
        } else {
            gx(66.0).min((available - gap * (columns as f32 - 1.0)) / columns as f32)
        };
        let card_h = gx(if two_rows { 68.0 } else { 105.0 });
        let (y1, y2) = if two_rows {
            (table_y + gx(75.0), table_y + gx(149.0))
        } else {
            (table_y + gx(75.0), table_y + gx(75.0))
        };
        for (i, card) in shown.iter().enumerate() {
            let row = if two_rows { i / columns } else { 0 };
            let col = if two_rows { i % columns } else { i };
            let count_row = if two_rows {
                if row == 0 { columns } else { shown.len() - columns }
            } else {
                shown.len()
            };
            let row_w = count_row as f32 * card_w + (count_row as f32 - 1.0) * gap;
            let x = tcx - row_w / 2.0 + col as f32 * (card_w + gap);
            let y = if row == 0 { y1 } else { y2 };
            draw_playing_card(pm, fonts, card, x, y, card_w, card_h, two_rows, false, false, None);
        }
        let combo_label = if tlmn {
            tlmn_combo_label(&last_play)
        } else {
            sam_combo_label(&shown.iter().map(|c| (*c).clone()).collect::<Vec<_>>())
        };
        if !combo_label.is_empty() {
            draw_text_centered(pm, fonts, &combo_label, tcx, table_y + table_h - gx(10.0), gx(11.0), true, &cp.accent2);
        }
    } else {
        let (msg, sub) = if waiting {
            let join = format!("NHẬP JOIN {room_id} ĐỂ VÀO BÀN");
            ("MỜI NGƯỜI CHƠI THAM GIA".to_string(), join)
        } else if played_count == 0 {
            let prev = get_str(&room, "previousWinnerUid").unwrap_or("");
            if !prev.is_empty() {
                ("NGƯỜI THẮNG VÁN TRƯỚC ĐI ĐẦU".to_string(), "NGƯỜI ĐẾN LƯỢT SẼ MỞ VÒNG MỚI".to_string())
            } else {
                ("CHỜ NƯỚC ĐÁNH ĐẦU TIÊN".to_string(), "NGƯỜI ĐẾN LƯỢT SẼ MỞ VÒNG MỚI".to_string())
            }
        } else if tlmn {
            ("VÒNG MỚI ĐANG CHỜ".to_string(), "VÒNG ĐÁNH ĐÃ ĐƯỢC DỌN".to_string())
        } else {
            ("VÒNG MỚI ĐANG CHỜ".to_string(), "NGƯỜI ĐẾN LƯỢT SẼ MỞ VÒNG MỚI".to_string())
        };
        draw_text_centered(pm, fonts, &msg, tcx, table_y + gx(122.0), gx(16.0), true, &pal.ink);
        draw_text_centered(pm, fonts, &sub, tcx, table_y + gx(155.0), gx(11.0), false, &pal.ink2);
    }

    // Sam status (chỉ sam): "BÁO SÂM" — JS sam.js samStatus.
    if !tlmn {
        if let Some(status) = get_str(&room, "samStatus") {
            let (text, color) = match status {
                "failed" => ("✕ LỦNG SÂM".to_string(), pal.red),
                "success" => ("✓ BÁO SÂM THÀNH CÔNG".to_string(), Rgba::from_hex("#0d4d78", 1.0)),
                _ => ("🔥 ĐANG BÁO SÂM".to_string(), Rgba::from_hex("#0d4d78", 1.0)),
            };
            let sx = WIDTH as f32 - gx(286.0);
            let sy = gx(82.0);
            fill_round_rect(pm, sx, sy, gx(236.0), gx(38.0), gx(12.0), color);
            stroke_round_rect(pm, sx, sy, gx(236.0), gx(38.0), gx(12.0), pal.accent, gx(1.5));
            draw_text_centered(pm, fonts, &text, WIDTH as f32 - gx(168.0), gx(107.0), gx(12.0), true, &pal.ink);
        }
    }

    // Pill chờ / đến lượt.
    if waiting {
        let px = WIDTH as f32 - gx(172.0);
        let py = gx(28.0);
        fill_round_rect(pm, px, py, gx(112.0), gx(40.0), gx(12.0), Rgba::from_hex("#104a75", 1.0));
        stroke_round_rect(pm, px, py, gx(112.0), gx(40.0), gx(12.0), pal.accent, gx(1.5));
        draw_text_centered(pm, fonts, "● PHÒNG CHỜ", WIDTH as f32 - gx(116.0), gx(54.0), gx(10.0), true, &pal.ink);
    } else if !turn_uid.is_empty() {
        let turn_name = players
            .iter()
            .find(|p| get_str(p, "uid").unwrap_or("") == turn_uid)
            .and_then(|p| get_str(p, "name"))
            .unwrap_or("Người chơi");
        let mut turn_text = format!("ĐẾN LƯỢT: {}", turn_name.to_uppercase());
        if tlmn {
            turn_text.push_str("  •  60 GIÂY");
        }
        let px = WIDTH as f32 / 2.0 - gx(235.0);
        let py = gx(684.0);
        fill_round_rect(pm, px, py, gx(470.0), gx(38.0), gx(12.0), cp.info_fill);
        stroke_round_rect(pm, px, py, gx(470.0), gx(38.0), gx(12.0), cp.info_border, gx(1.5));
        crate::theme::draw_text_max(pm, fonts, fam(true), &turn_text, WIDTH as f32 / 2.0, gx(709.0), gx(13.0), pal.ink, "center", Some(gx(450.0)));
    }

    // Footer.
    let footer = if tlmn {
        let practice = room.get("practice").and_then(|v| v.as_bool()).unwrap_or(false);
        if practice {
            "LUYỆN TẬP VS AI • KHÔNG TRỪ XU".to_string()
        } else if waiting {
            "CHỦ PHÒNG GÕ START KHI ĐỦ NGƯỜI • TỪ 2 ĐẾN 4 NGƯỜI".to_string()
        } else {
            "BÀI RIÊNG QUA INBOX • NHÓM CHỈ HIỆN LÁ BÀI VỪA ĐÁNH".to_string()
        }
    } else if let Some(notice) = get_str(spec, "notice") {
        notice.chars().take(90).collect()
    } else {
        "LẺ • ĐÔI • SÁM • SẢNH • TỨ QUÝ • BÁO SÂM".to_string()
    };
    let footer_color = if !tlmn && spec.get("notice").is_some() { cp.accent2 } else { pal.mute };
    draw_text_centered(pm, fonts, &footer, WIDTH as f32 / 2.0, gx(744.0), gx(10.0), false, &footer_color);
}

// --- Bài trên tay (sam.js / tlmn.js renderHand — chung) ------------------------

fn render_card_hand(pm: &mut Pixmap, fonts: &Fonts, pal: &Palette, cp: &CardPalette, game: CardGame, spec: &Value, tc: &RandomTextColors) {
    let tlmn = game == CardGame::Tlmn;
    let room = spec.get("room").cloned().unwrap_or(Value::Null);
    let player = spec.get("player").cloned().unwrap_or(Value::Null);
    let hand = get_arr(spec, "hand");
    let is_admin = spec.get("isAdmin").and_then(|v| v.as_bool()).unwrap_or(false);
    let is_turn = spec.get("isTurn").and_then(|v| v.as_bool()).unwrap_or(false);
    let bet = get_i64(&room, "bet", if tlmn { 5000 } else { 300 });
    let room_id = get_str(&room, "id").unwrap_or("?");
    let player_name = get_str(&player, "name").unwrap_or("Người chơi");

    let (header, title) = if tlmn {
        (
            if is_admin { "JOHNTRAN / ADMIN ROYAL HAND" } else { "JOHNTRAN / PRIVATE HAND" },
            if is_admin { "BÀI HOÀNG GIA" } else { "BÀI CỦA BẠN" },
        )
    } else {
        (
            if is_admin { "JOHNTRAN / ADMIN ROYAL HAND" } else { "JOHNTRAN / PRIVATE HAND" },
            if is_admin { "BÀI HOÀNG GIA" } else { "BÀI CỦA BẠN" },
        )
    };
    let header_color = if tlmn {
        if is_admin { Rgba::from_hex("#f5d58b", 1.0) } else { tc.accent }
    } else if is_admin {
        cp.accent2
    } else {
        tc.accent
    };
    let title_color = if tlmn {
        if is_admin { Rgba::from_hex("#ffe4a0", 1.0) } else { pal.ink }
    } else if is_admin {
        cp.accent2
    } else {
        pal.ink
    };
    draw_text(pm, fonts, header, gx(58.0), gx(52.0), gx(12.0), true, &header_color);
    draw_text_centered(pm, fonts, title, WIDTH as f32 / 2.0, gx(108.0), gx(if tlmn { 35.0 } else { 36.0 }), true, &title_color);
    let subtitle = format!("{} • BÀN #{} • CÒN {} LÁ", player_name.to_uppercase(), room_id, hand.len());
    let subtitle_color = if tlmn { Rgba::from_hex("#c4ded0", 1.0) } else { pal.ink2 };
    draw_text_centered(pm, fonts, &subtitle, WIDTH as f32 / 2.0, gx(146.0), gx(14.0), false, &subtitle_color);

    // Panel bài.
    let panel_stroke = if is_admin { pal.accent } else { cp.card_border };
    fill_round_rect(pm, gx(36.0), gx(177.0), WIDTH as f32 - gx(72.0), gx(309.0), gx(21.0), cp.card1);
    stroke_round_rect(pm, gx(36.0), gx(177.0), WIDTH as f32 - gx(72.0), gx(309.0), gx(21.0), panel_stroke, gx(1.5));
    if hand.is_empty() {
        draw_text_centered(pm, fonts, "BẠN ĐÃ HẾT BÀI!", WIDTH as f32 / 2.0, gx(337.0), gx(30.0), true, &pal.green);
    } else {
        let (card_w, card_h, gap, card_y) = if tlmn {
            let g = if hand.len() > 10 { gx(-12.0) } else if hand.len() > 7 { gx(-4.0) } else { gx(5.0) };
            (gx(82.0), gx(170.0), g, gx(235.0))
        } else {
            let g = if hand.len() > 8 { gx(-8.0) } else { gx(3.0) };
            (gx(86.0), gx(176.0), g, gx(229.0))
        };
        let total = hand.len() as f32 * card_w + (hand.len() as f32 - 1.0) * gap;
        let start_x = gx(49.0).max((WIDTH as f32 - total) / 2.0);
        for (i, card) in hand.iter().enumerate() {
            let x = start_x + i as f32 * (card_w + gap);
            draw_playing_card(pm, fonts, card, x, card_y, card_w, card_h, false, is_admin, false, Some(i as i64 + 1));
        }
    }

    // Panel hướng dẫn.
    fill_round_rect(pm, gx(42.0), gx(511.0), WIDTH as f32 - gx(84.0), gx(178.0), gx(18.0), cp.card1);
    stroke_round_rect(pm, gx(42.0), gx(511.0), WIDTH as f32 - gx(84.0), gx(178.0), gx(18.0), cp.card_border, gx(1.5));
    let active_text = if is_turn { "● ĐẾN LƯỢT BẠN" } else { "🔒 BÀI RIÊNG CỦA BẠN" };
    let active_color = if is_turn { pal.green } else { cp.accent2 };
    draw_text(pm, fonts, active_text, gx(70.0), gx(548.0), gx(17.0), true, &active_color);
    let lines: Vec<(&str, Rgba, f32)> = if tlmn {
        vec![
            ("ĐÁNH • Lẻ: 4r | Đôi: doi 4 | Sám: sam 7 | Sảnh: sanh 345", pal.ink, gx(13.0)),
            ("CHỌN • chon 1,2 | Gợi ý: goiy | Tự đánh: auto", pal.green, gx(13.0)),
            ("HÀNG • tuquy 4 | Đôi thông: 3dt / 4dt | Bỏ lượt: bo", pal.ink2, gx(12.0)),
        ]
    } else {
        vec![
            ("ĐÁNH • Lẻ: 3b | Đôi: doi 7 | Sám: sam 9 | Tứ quý: tuquy 5", pal.ink, gx(13.0)),
            ("SẢNH • sanh 345 | Chọn lá: chon 1,2 | Bỏ lượt: pass", pal.green, gx(13.0)),
            ("BÁO SÂM • baosam | Sâm so số, không so chất", pal.ink2, gx(12.0)),
        ]
    };
    for (i, (text, color, size)) in lines.iter().enumerate() {
        draw_text(pm, fonts, text, gx(70.0), gx(582.0 + i as f32 * 34.0), *size, false, color);
    }
    draw_text_centered(pm, fonts, "SỐ TRÊN LÁ = THỨ TỰ CHỌN • BÍCH (b) CHUỒN (ch) RÔ (r) CƠ (c)", WIDTH as f32 / 2.0, gx(676.0), gx(10.0), false, &pal.mute);
    let footer = if tlmn {
        let practice = room.get("practice").and_then(|v| v.as_bool()).unwrap_or(false);
        let mode = get_str(&room, "mode").unwrap_or("countCards");
        if practice {
            "LUYỆN TẬP VS AI • KHÔNG TRỪ XU".to_string()
        } else {
            format!("CƯỢC {}$ • {}", fmt_comma(bet), if mode == "ranking" { "NHẤT NHÌ BA BÉT" } else { "ĐẾM LÁ" })
        }
    } else {
        format!("CƯỢC {} XU • SÂM LỐC", fmt_vi(bet.max(0) as u64))
    };
    let footer_color = if is_admin { cp.accent2 } else { pal.mute };
    draw_text_centered(pm, fonts, &footer, WIDTH as f32 / 2.0, gx(744.0), gx(10.0), false, &footer_color);
}

fn render_sam(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let cp = card_palette();
    let h = gx(780.0) as u32;
    let mut pm = new_pixmap(WIDTH, h);
    paint_aurora_background(&mut pm, WIDTH, h);
    let view = get_str(spec, "view").unwrap_or("table");
    if view == "hand" {
        render_card_hand(&mut pm, &fonts, &pal, &cp, CardGame::Sam, spec, &tc);
    } else {
        render_card_table(&mut pm, &fonts, &pal, &cp, CardGame::Sam, spec, &tc);
    }
    pm
}

fn render_tlmn(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let cp = card_palette();
    let h = gx(780.0) as u32;
    let mut pm = new_pixmap(WIDTH, h);
    paint_aurora_background(&mut pm, WIDTH, h);
    let view = get_str(spec, "view").unwrap_or("table");
    if view == "hand" {
        render_card_hand(&mut pm, &fonts, &pal, &cp, CardGame::Tlmn, spec, &tc);
    } else {
        render_card_table(&mut pm, &fonts, &pal, &cp, CardGame::Tlmn, spec, &tc);
    }
    pm
}

// --- Cờ Caro (caro.js renderCaro) --------------------------------------------

/// Chuẩn hoá bàn cờ 16×16 (256 ô) về ["X"|"O"|null] — JS caro.js normalizeBoard.
/// `board`: mảng 256 phần tử, hoặc object {cells:[...]} / {board:[...]}.
fn normalize_caro_board(session: &Value) -> Vec<Option<char>> {
    let mut cells: Vec<Option<char>> = vec![None; 256];
    let raw = session
        .get("board")
        .and_then(|b| b.as_array())
        .or_else(|| session.get("cells").and_then(|b| b.as_array()));
    if let Some(arr) = raw {
        for (i, v) in arr.iter().take(256).enumerate() {
            cells[i] = match v {
                Value::String(s) if s == "X" || s == "x" => Some('X'),
                Value::String(s) if s == "O" || s == "o" => Some('O'),
                _ => None,
            };
        }
    }
    cells
}

fn draw_caro_player(
    pm: &mut Pixmap,
    fonts: &Fonts,
    pal: &Palette,
    player: Option<&Value>,
    symbol: char,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    active: bool,
) {
    let color = if symbol == 'X' { pal.accent } else { pal.gold };
    let strip = if active { Some(color) } else { None };
    panel_aurora(pm, x, y, w, h, gx(14.0), strip);
    let chip_x = x + gx(14.0);
    let chip_y = y + gx(13.0);
    let chip = gx(48.0);
    fill_round_rect(pm, chip_x, chip_y, chip, chip, gx(10.0), Rgba(color.0, color.1, color.2, 0.16));
    stroke_round_rect(pm, chip_x, chip_y, chip, chip, gx(10.0), color, 1.0f32.max(gx(1.0)));
    draw_text_centered(pm, fonts, &symbol.to_string(), chip_x + chip / 2.0, chip_y + gx(33.0), gx(26.0), true, &color);
    let text_x = chip_x + chip + gx(15.0);
    let kind = player.and_then(|p| get_str(p, "kind")).unwrap_or("");
    let label = if kind == "bot" {
        "BOT AI"
    } else if player.is_some() {
        "NGƯỜI CHƠI"
    } else {
        "CHƯA CÓ ĐỐI THỦ"
    };
    let label_color = if active { color } else { pal.mute };
    draw_text(pm, fonts, label, text_x, y + gx(28.0), gx(10.0), true, &label_color);
    let name = player
        .and_then(|p| get_str(p, "name"))
        .map(|s| s.to_string())
        .unwrap_or_else(|| if kind == "bot" { "Bot AI".to_string() } else { "Đang chờ...".to_string() });
    let name_w = w - (text_x - x) - gx(12.0);
    crate::theme::draw_text_max(pm, fonts, fam(true), &name, text_x, y + gx(56.0), gx(18.0), pal.ink, "left", Some(name_w));
    if active {
        draw_text_right(pm, fonts, "ĐANG ĐI", x + w - gx(15.0), y + gx(20.0), gx(9.0), true, &color);
    }
}

fn render_caro(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let h = gx(1400.0) as u32;
    let mut pm = new_pixmap(WIDTH, h);
    paint_aurora_background(&mut pm, WIDTH, h);
    let session = spec.get("session").cloned().unwrap_or(Value::Null);
    let board = normalize_caro_board(&session);
    let mode = get_str(&session, "mode").unwrap_or("solo");
    let status = get_str(&session, "status").unwrap_or("waiting");
    let turn_symbol = get_str(&session, "turnSymbol").unwrap_or("X");
    let moves = get_i64(&session, "moves", 0);
    let players = session.get("players").cloned().unwrap_or(Value::Null);
    let player_x = players.get("X").cloned().unwrap_or(Value::Null);
    let player_o = players.get("O").cloned().unwrap_or(Value::Null);
    let px = if player_x.is_null() { None } else { Some(&player_x) };
    let po = if player_o.is_null() { None } else { Some(&player_o) };

    // Header — JS caro.js renderCaro.
    draw_text(&mut pm, &fonts, "JOHNTRAN / GAME CENTER", gx(58.0), gx(53.0), gx(12.0), true, &tc.accent);
    draw_text_centered(&mut pm, &fonts, "CỜ CARO", WIDTH as f32 / 2.0, gx(112.0), gx(38.0), true, &pal.ink);
    let mode_label = if mode == "solo" {
        "ĐẤU VỚI BOT AI • CỜ CARO 16×16"
    } else {
        "ĐẤU 2 NGƯỜI • CỜ CARO 16×16"
    };
    draw_text_centered(&mut pm, &fonts, mode_label, WIDTH as f32 / 2.0, gx(148.0), gx(14.0), false, &pal.ink2);
    draw_text_centered(&mut pm, &fonts, "16 × 16 / 256 Ô / 5 QUÂN LIÊN TIẾP ĐỂ THẮNG", WIDTH as f32 / 2.0, gx(176.0), gx(10.0), false, &pal.mute);

    // 2 panel người chơi.
    let side_margin = gx(58.0);
    let gap = gx(16.0);
    let panel_y = gx(204.0);
    let panel_h = gx(76.0);
    let panel_w = (WIDTH as f32 - side_margin * 2.0 - gap) / 2.0;
    draw_caro_player(&mut pm, &fonts, &pal, px, 'X', side_margin, panel_y, panel_w, panel_h, status == "active" && turn_symbol == "X");
    draw_caro_player(&mut pm, &fonts, &pal, po, 'O', side_margin + panel_w + gap, panel_y, panel_w, panel_h, status == "active" && turn_symbol == "O");

    // Thanh trạng thái lượt.
    let status_bar_y = gx(294.0);
    let status_bar_h = gx(34.0);
    fill_round_rect(&mut pm, side_margin, status_bar_y, WIDTH as f32 - side_margin * 2.0, status_bar_h, gx(10.0), Rgba(255, 255, 255, 0.035));
    let (turn_status, turn_color) = match status {
        "waiting" => ("ĐANG CHỜ NGƯỜI CHƠI THAM GIA...".to_string(), pal.ink2),
        "ended" => {
            let winner = get_str(&session, "winnerSymbol").unwrap_or("");
            if winner.is_empty() {
                ("VÁN ĐÃ KẾT THÚC — HÒA!".to_string(), pal.ink2)
            } else {
                (format!("VÁN ĐÃ KẾT THÚC — {winner} THẮNG!"), pal.ink)
            }
        }
        _ => {
            let turn_name = if turn_symbol == "X" {
                get_str(&player_x, "name").unwrap_or("X")
            } else {
                get_str(&player_o, "name").unwrap_or("O")
            };
            (
                format!("LƯỢT ĐI: {turn_symbol} — {turn_name}"),
                if turn_symbol == "X" { pal.accent } else { pal.gold },
            )
        }
    };
    draw_text_centered(&mut pm, &fonts, &turn_status, WIDTH as f32 / 2.0, status_bar_y + gx(22.0), gx(13.0), true, &turn_color);
    draw_text_right(&mut pm, &fonts, &format!("NƯỚC ĐI: {moves}"), WIDTH as f32 - gx(75.0), status_bar_y + gx(22.0), gx(10.0), true, &pal.ink2);

    // Bàn cờ 16×16.
    let cell_size = gx(50.0);
    let cell_gap = gx(3.0);
    let board_size = 16.0 * cell_size + 15.0 * cell_gap;
    let board_x = (WIDTH as f32 - board_size) / 2.0;
    let board_y = gx(350.0);
    panel_aurora(&mut pm, board_x - gx(17.0), board_y - gx(17.0), board_size + gx(34.0), board_size + gx(34.0), gx(18.0), None);
    for row in 0..16 {
        for col in 0..16 {
            let idx = row * 16 + col;
            let x = board_x + col as f32 * (cell_size + cell_gap);
            let y = board_y + row as f32 * (cell_size + cell_gap);
            let value = board[idx];
            let (fill, stroke, stroke_w) = match value {
                Some('X') => (Rgba(pal.accent.0, pal.accent.1, pal.accent.2, 0.15), pal.accent, 1.5f32),
                Some('O') => (Rgba(pal.gold.0, pal.gold.1, pal.gold.2, 0.15), pal.gold, 1.5f32),
                _ => (Rgba(255, 255, 255, 0.035), Rgba(85, 214, 232, 0.24), 1.0f32),
            };
            fill_round_rect(&mut pm, x, y, cell_size, cell_size, gx(6.0), fill);
            stroke_round_rect(&mut pm, x, y, cell_size, cell_size, gx(6.0), stroke, stroke_w);
            match value {
                Some(sym) => {
                    let c = if sym == 'X' { pal.accent } else { pal.gold };
                    draw_text_centered(&mut pm, &fonts, &sym.to_string(), x + cell_size / 2.0, y + cell_size * 0.66, gx(25.0), true, &c);
                }
                None => {
                    draw_text_centered(&mut pm, &fonts, &format!("{:03}", idx + 1), x + cell_size / 2.0, y + cell_size * 0.66, gx(13.0), true, &pal.mute);
                }
            }
        }
    }

    // Chú thích dưới bàn.
    let footer_y = gx(1260.0);
    let legend_x = gx(94.0);
    let legend_cell = gx(30.0);
    let legend_gap = gx(12.0);
    for (i, (sym, color)) in [('X', pal.accent), ('O', pal.gold)].iter().enumerate() {
        let item_x = legend_x + i as f32 * gx(125.0);
        fill_round_rect(&mut pm, item_x, footer_y - gx(24.0), legend_cell, legend_cell, gx(7.0), Rgba(color.0, color.1, color.2, 0.16));
        stroke_round_rect(&mut pm, item_x, footer_y - gx(24.0), legend_cell, legend_cell, gx(7.0), *color, 1.0f32);
        draw_text_centered(&mut pm, &fonts, &sym.to_string(), item_x + legend_cell / 2.0, footer_y - gx(2.0), gx(17.0), true, color);
        draw_text(&mut pm, &fonts, &format!("{sym} / QUÂN {sym}"), item_x + legend_cell + legend_gap, footer_y - gx(1.0), gx(11.0), true, &pal.ink2);
    }
    draw_text_right(&mut pm, &fonts, "Ô TRỐNG HIỂN THỊ SỐ 001–256 • GỬI SỐ VÀO CHAT ĐỂ ĐÁNH", WIDTH as f32 - gx(58.0), footer_y + gx(34.0), gx(10.0), true, &tc.accent);
    draw_text_centered(&mut pm, &fonts, "JOHNTRAN • CARO BOARD", WIDTH as f32 / 2.0, gx(1368.0), gx(9.0), false, &pal.mute);
    pm
}

// --- Nối Từ — thẻ hướng dẫn (noituGuide.js) ----------------------------------
// Hình minh hoạ (sách/não/cúp) vẽ lại đơn giản bằng vector — không
// pixel-identical với bản JS (path chi tiết), giữ đúng bố cục/màu/tỉ lệ.

/// Vẽ 1 đường cong bậc 2 (quadratic) — dùng cho nếp gấp não, nụ cười...
fn stroke_quad(pm: &mut Pixmap, x0: f32, y0: f32, cx: f32, cy: f32, x1: f32, y1: f32, color: Rgba, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.quad_to(cx, cy, x1, y1);
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, color, width);
    }
}

/// Xoay 1 điểm quanh gốc (0,0) — dùng cho biển gỗ chibi, mảnh puzzle.
fn rot_pt(x: f32, y: f32, angle: f32) -> (f32, f32) {
    let c = angle.cos();
    let s = angle.sin();
    (x * c - y * s, x * s + y * c)
}

/// Vẽ hình chữ nhật xoay (4 góc) — mảnh puzzle, biển gỗ.
fn fill_rot_rect(pm: &mut Pixmap, cx: f32, cy: f32, w: f32, h: f32, angle: f32, color: Rgba) {
    let pts: Vec<(f32, f32)> = [(-w / 2.0, -h / 2.0), (w / 2.0, -h / 2.0), (w / 2.0, h / 2.0), (-w / 2.0, h / 2.0)]
        .iter()
        .map(|(x, y)| {
            let (rx, ry) = rot_pt(*x, *y, angle);
            (cx + rx, cy + ry)
        })
        .collect();
    fill_poly(pm, &pts, color);
}

fn draw_noitu_book(pm: &mut Pixmap, ox: f32, oy: f32, sc: f32) {
    let p = |x: f32, y: f32| (g1280(ox + x * sc), g1280(oy + y * sc));
    let w2 = g1280(5.0 * sc).max(1.0);
    // Khối trang.
    let page_pts = [(18.0, 128.0), (250.0, 48.0), (366.0, 105.0), (116.0, 194.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &page_pts, Rgba::from_hex("#e8d6b8", 1.0));
    stroke_poly(pm, &page_pts, Rgba::from_hex("#7f5e43", 1.0), w2, true);
    for i in 0..6 {
        let (x0, y0) = p(36.0 + i as f32 * 36.0, 128.0 - i as f32 * 12.0);
        let (x1, y1) = p(102.0 + i as f32 * 36.0, 158.0 - i as f32 * 12.0);
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            stroke_path(pm, &path, Rgba(140, 110, 70, 0.5), g1280(3.0 * sc).max(1.0));
        }
    }
    // Bìa (gradient xanh).
    let cover_pts = [(10.0, 95.0), (246.0, 8.0), (380.0, 72.0), (124.0, 168.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    let mut pb = PathBuilder::new();
    pb.move_to(cover_pts[0].0, cover_pts[0].1);
    for (x, y) in &cover_pts[1..] {
        pb.line_to(*x, *y);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let (x0, y0) = p(20.0, 30.0);
        let (x1, y1) = p(300.0, 180.0);
        fill_path_linear(
            pm,
            &path,
            x0,
            y0,
            x1,
            y1,
            &[
                (0.0, Rgba::from_hex("#70c9e9", 1.0)),
                (0.55, Rgba::from_hex("#287da7", 1.0)),
                (1.0, Rgba::from_hex("#16415e", 1.0)),
            ],
        );
        stroke_path(pm, &path, Rgba::from_hex("#67c9ed", 1.0), w2);
    }
    // Gáy + cạnh bìa.
    let spine = [(10.0, 95.0), (124.0, 168.0), (116.0, 194.0), (18.0, 128.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &spine, Rgba::from_hex("#123f57", 1.0));
    stroke_poly(pm, &spine, Rgba::from_hex("#67c9ed", 1.0), g1280(2.0 * sc).max(1.0), true);
    let side = [(124.0, 168.0), (380.0, 72.0), (366.0, 105.0), (116.0, 194.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &side, Rgba::from_hex("#0f3547", 1.0));
    stroke_poly(pm, &side, Rgba::from_hex("#67c9ed", 1.0), g1280(2.0 * sc).max(1.0), true);
    // Tấm nhãn trên bìa.
    let plate_pts = [(105.0, 54.0), (224.0, 12.0), (286.0, 42.0), (163.0, 87.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    let mut pb = PathBuilder::new();
    pb.move_to(plate_pts[0].0, plate_pts[0].1);
    for (x, y) in &plate_pts[1..] {
        pb.line_to(*x, *y);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let (x0, y0) = p(105.0, 54.0);
        let (x1, y1) = p(286.0, 42.0);
        fill_path_linear(
            pm,
            &path,
            x0,
            y0,
            x1,
            y1,
            &[(0.0, Rgba::from_hex("#fde9ba", 1.0)), (1.0, Rgba::from_hex("#e7c084", 1.0))],
        );
        stroke_path(pm, &path, Rgba::from_hex("#a58d6f", 1.0), g1280(2.0 * sc).max(1.0));
    }
    // Dải ruy băng đỏ.
    let ribbon_pts = [(47.0, 149.0), (82.0, 164.0), (76.0, 248.0), (48.0, 232.0), (22.0, 248.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &ribbon_pts, Rgba::from_hex("#ff654c", 1.0));
    stroke_poly(pm, &ribbon_pts, Rgba::from_hex("#b94032", 1.0), g1280(2.0 * sc).max(1.0), true);
    // Đinh tán 4 góc bìa.
    for (dx, dy) in [(20.0, 125.0), (238.0, 30.0), (367.0, 83.0), (128.0, 166.0)] {
        let (cx, cy) = p(dx, dy);
        fill_circle(pm, cx, cy, g1280(3.5 * sc).max(1.0), &Rgba::from_hex("#ff654c", 1.0));
    }
}

fn draw_noitu_brain(pm: &mut Pixmap, ox: f32, oy: f32, sc: f32) {
    let p = |x: f32, y: f32| (g1280(ox + x * sc), g1280(oy + y * sc));
    let w2 = g1280(2.5 * sc).max(1.0);
    // 8 thùy não — gradient tròn hồng.
    for (lx, ly, rx, ry) in [
        (105.0, 85.0, 42.0, 44.0),
        (148.0, 58.0, 36.0, 36.0),
        (172.0, 103.0, 44.0, 45.0),
        (70.0, 135.0, 37.0, 36.0),
        (120.0, 142.0, 40.0, 38.0),
        (158.0, 158.0, 36.0, 34.0),
        (64.0, 102.0, 30.0, 28.0),
        (88.0, 52.0, 28.0, 26.0),
    ] {
        let (cx, cy) = p(lx, ly);
        let (gx0, gy0) = p(lx - 12.0, ly - 15.0);
        fill_ellipse_radial(
            pm,
            cx,
            cy,
            g1280(rx * sc),
            g1280(ry * sc),
            gx0,
            gy0,
            g1280(rx.max(ry) * sc).max(1.0),
            &[
                (0.0, Rgba::from_hex("#ffb49e", 1.0)),
                (0.62, Rgba::from_hex("#f27e70", 1.0)),
                (1.0, Rgba::from_hex("#bd514d", 1.0)),
            ],
        );
        if let Some(e) = ellipse_path(cx, cy, g1280(rx * sc), g1280(ry * sc)) {
            stroke_path(pm, &e, Rgba::from_hex("#a84946", 1.0), w2);
        }
    }
    // Nếp gấp.
    let fold = Rgba(139, 53, 54, 0.58);
    let fw = g1280(3.0 * sc).max(1.0);
    for (x0, y0, cx, cy, x1, y1) in [
        (84.0, 92.0, 102.0, 78.0, 122.0, 92.0),
        (122.0, 92.0, 134.0, 105.0, 122.0, 116.0),
        (66.0, 122.0, 78.0, 112.0, 95.0, 116.0),
        (135.0, 132.0, 150.0, 122.0, 165.0, 132.0),
        (96.0, 142.0, 112.0, 132.0, 128.0, 142.0),
        (150.0, 70.0, 160.0, 88.0, 158.0, 105.0),
        (70.0, 68.0, 88.0, 58.0, 104.0, 68.0),
    ] {
        let (ax, ay) = p(x0, y0);
        let (bx, by) = p(cx, cy);
        let (cx2, cy2) = p(x1, y1);
        stroke_quad(pm, ax, ay, bx, by, cx2, cy2, fold, fw);
    }
    // Cuống não.
    let stem_pts = [(88.0, 190.0), (150.0, 190.0), (141.0, 226.0), (97.0, 226.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &stem_pts, Rgba::from_hex("#e7b48b", 1.0));
    stroke_poly(pm, &stem_pts, Rgba::from_hex("#966b58", 1.0), w2, true);
    for x in [101.0, 124.0] {
        let (x0, y0) = p(x, 192.0);
        let (x1, y1) = p(x, 216.0);
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            stroke_path(pm, &path, Rgba::from_hex("#966b58", 1.0), g1280(2.0 * sc).max(1.0));
        }
    }
}

fn draw_noitu_trophy(pm: &mut Pixmap, ox: f32, oy: f32, sc: f32) {
    let p = |x: f32, y: f32| (g1280(ox + x * sc), g1280(oy + y * sc));
    let w2 = g1280(2.0 * sc).max(1.0);
    let gold = Rgba::from_hex("#f7d36e", 1.0);
    let gold_dark = Rgba::from_hex("#b98731", 1.0);
    // Đế + thân đế.
    let (bx, by) = p(26.0, 214.0);
    fill_round_rect(pm, bx, by, g1280(100.0 * sc), g1280(14.0 * sc), g1280(4.0 * sc), gold);
    stroke_round_rect(pm, bx, by, g1280(100.0 * sc), g1280(14.0 * sc), g1280(4.0 * sc), gold_dark, w2);
    let (bx2, by2) = p(41.0, 197.0);
    let mut pb = PathBuilder::new();
    pb.move_to(bx2, by2);
    pb.line_to(bx2 + g1280(70.0 * sc), by2);
    pb.line_to(bx2 + g1280(70.0 * sc), by2 + g1280(18.0 * sc));
    pb.line_to(bx2, by2 + g1280(18.0 * sc));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(pm, &path, bx2, by2, bx2, by2 + g1280(18.0 * sc), &[(0.0, Rgba::from_hex("#f7d36e", 1.0)), (1.0, Rgba::from_hex("#c78f1f", 1.0))]);
        stroke_path(pm, &path, gold_dark, w2);
    }
    let (sx, sy) = p(63.0, 177.0);
    fill_round_rect(pm, sx, sy, g1280(26.0 * sc), g1280(24.0 * sc), g1280(4.0 * sc), gold);
    stroke_round_rect(pm, sx, sy, g1280(26.0 * sc), g1280(24.0 * sc), g1280(4.0 * sc), gold_dark, w2);
    // Quai (arc 2 bên).
    let (hx, hy) = p(36.0, 102.0);
    if let Some(a) = arc_path(hx, hy, g1280(23.0 * sc), std::f32::consts::PI * 0.62, std::f32::consts::PI * 1.42) {
        stroke_path(pm, &a, Rgba::from_hex("#f3c64a", 1.0), g1280(7.0 * sc).max(1.0));
    }
    let (hx2, hy2) = p(116.0, 102.0);
    if let Some(a) = arc_path(hx2, hy2, g1280(23.0 * sc), -std::f32::consts::PI * 0.42, std::f32::consts::PI * 0.38) {
        stroke_path(pm, &a, Rgba::from_hex("#f3c64a", 1.0), g1280(7.0 * sc).max(1.0));
    }
    // Thân cúp.
    let cup_pts = [(16.0, 52.0), (135.0, 52.0), (126.0, 88.0), (113.0, 126.0), (97.0, 158.0), (54.0, 158.0), (38.0, 126.0), (25.0, 88.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    let mut pb = PathBuilder::new();
    pb.move_to(cup_pts[0].0, cup_pts[0].1);
    for (x, y) in &cup_pts[1..] {
        pb.line_to(*x, *y);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let (x0, y0) = p(0.0, 0.0);
        let (x1, y1) = p(90.0, 130.0);
        fill_path_linear(
            pm,
            &path,
            x0,
            y0,
            x1,
            y1,
            &[
                (0.0, Rgba::from_hex("#fff3a4", 1.0)),
                (0.4, Rgba::from_hex("#f5c64d", 1.0)),
                (0.75, Rgba::from_hex("#bf7e17", 1.0)),
                (1.0, Rgba::from_hex("#70420a", 1.0)),
            ],
        );
        stroke_path(pm, &path, Rgba::from_hex("#a97014", 1.0), g1280(3.0 * sc).max(1.0));
    }
    // Đường viền trên thân + ngôi sao + highlight.
    let (lx0, ly0) = p(30.0, 62.0);
    let (lx1, ly1) = p(122.0, 62.0);
    let mut pb = PathBuilder::new();
    pb.move_to(lx0, ly0);
    pb.line_to(lx1, ly1);
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, Rgba(255, 244, 190, 0.7), g1280(3.0 * sc).max(1.0));
    }
    let (stx, sty) = p(76.0, 108.0);
    let sr = g1280(13.0 * sc).max(2.0);
    let star: Vec<(f32, f32)> = (0..10)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
            let r = if i % 2 == 0 { sr } else { sr * 0.42 };
            (stx + r * a.cos(), sty + r * a.sin())
        })
        .collect();
    fill_poly(pm, &star, Rgba::from_hex("#fff2ad", 1.0));
    let (ex, ey) = p(58.0, 92.0);
    if let Some(e) = ellipse_path(ex, ey, g1280(6.0 * sc).max(1.0), g1280(18.0 * sc).max(1.0)) {
        fill_path(pm, &e, Rgba(255, 255, 255, 0.35));
    }
}

fn render_noitu_guide(_spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH as f32;
    let h = g1280(640.0);
    let mut pm = new_pixmap(WIDTH, h as u32);
    paint_aurora_background_opts(
        &mut pm,
        WIDTH,
        h as u32,
        &BgOptions { veil_alpha: [0.12, 0.17, 0.25], vignette_alpha: 0.18, aurora_strength: 0.14 },
    );
    // Lưới chéo mờ — JS noituGuide.js (grid).
    let step = g1280(38.0);
    let grid_color = Rgba(91, 164, 255, 0.075);
    let mut offset = -h;
    while offset < w {
        let mut pb = PathBuilder::new();
        pb.move_to(offset, 0.0);
        pb.line_to(offset + h, h);
        if let Some(path) = pb.finish() {
            stroke_path(&mut pm, &path, grid_color, 1.0);
        }
        offset += step;
    }
    // Khung đôi.
    stroke_round_rect(&mut pm, 16.0, 16.0, w - 32.0, h - 32.0, g1280(20.0), Rgba::from_hex("#287eff", 1.0), g1280(5.0));
    stroke_round_rect(&mut pm, 29.0, 29.0, w - 58.0, h - 58.0, g1280(13.0), Rgba::from_hex("#8bd9ff", 1.0), g1280(2.0));
    // Góc L 4 góc.
    let bracket_color = Rgba::from_hex("#62caff", 1.0);
    let bw = g1280(4.0);
    let bl = g1280(82.0);
    for (cx, cy, sx, sy) in [
        (32.0, 32.0, 1.0f32, 1.0f32),
        (w - 32.0, 32.0, -1.0, 1.0),
        (32.0, h - 32.0, 1.0, -1.0),
        (w - 32.0, h - 32.0, -1.0, -1.0),
    ] {
        let (gx0, gy0) = (g1280(cx), g1280(cy));
        let mut pb = PathBuilder::new();
        pb.move_to(gx0 + sx * bl, gy0);
        pb.line_to(gx0, gy0);
        pb.line_to(gx0, gy0 + sy * bl);
        if let Some(path) = pb.finish() {
            stroke_path(&mut pm, &path, bracket_color, bw);
        }
    }
    // 4 huy hiệu HUD.
    let seal_color = Rgba::from_hex("#58b8ff", 1.0);
    for (i, (sx, sy)) in [(78.0, 78.0), (1202.0, 78.0), (78.0, 562.0), (1202.0, 562.0)].iter().enumerate() {
        let (cx, cy) = (g1280(*sx), g1280(*sy));
        fill_circle(&mut pm, cx, cy, g1280(34.0), &Rgba(4, 13, 32, 0.34));
        stroke_circle(&mut pm, cx, cy, g1280(34.0), &Rgba::from_hex("#2784ff", 1.0), g1280(3.0));
        let glyph = ["✦", "◆", "▤", "⚔"][i];
        draw_text_centered(&mut pm, &fonts, glyph, cx, cy + g1280(10.0), g1280(30.0), true, &seal_color);
    }
    // 3 hình minh hoạ.
    draw_noitu_book(&mut pm, 168.0, 220.0, 1.02);
    draw_noitu_brain(&mut pm, 297.0, 146.0, 1.42);
    draw_noitu_trophy(&mut pm, 1114.0, 220.0, 1.12);
    // Tiêu đề.
    draw_text_centered(&mut pm, &fonts, "NỐI TỪ", g1280(830.0), g1280(310.0) + 2.0, g1280(104.0), true, &Rgba(0, 0, 0, 0.55));
    draw_text_centered(&mut pm, &fonts, "NỐI TỪ", g1280(830.0), g1280(310.0), g1280(104.0), true, &tc.primary);
    // Biển phụ đề.
    let plate_x = g1280(592.0);
    let plate_y = g1280(370.0);
    let plate_w = g1280(474.0);
    let plate_h = g1280(62.0);
    let mut pb = PathBuilder::new();
    pb.move_to(plate_x + g1280(16.0), plate_y);
    pb.line_to(plate_x + plate_w - g1280(16.0), plate_y);
    pb.line_to(plate_x + plate_w, plate_y + g1280(16.0));
    pb.line_to(plate_x + plate_w, plate_y + plate_h - g1280(16.0));
    pb.line_to(plate_x + plate_w - g1280(16.0), plate_y + plate_h);
    pb.line_to(plate_x + g1280(16.0), plate_y + plate_h);
    pb.line_to(plate_x, plate_y + plate_h - g1280(16.0));
    pb.line_to(plate_x, plate_y + g1280(16.0));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(
            &mut pm,
            &path,
            plate_x,
            plate_y,
            plate_x,
            plate_y + plate_h,
            &[(0.0, Rgba(8, 26, 58, 0.34)), (1.0, Rgba(8, 13, 29, 0.42))],
        );
        stroke_path(&mut pm, &path, Rgba::from_hex("#2585ff", 1.0), g1280(3.0));
    }
    draw_text_centered(&mut pm, &fonts, "ĐẠI CHIẾN TỪ VỰNG TIẾNG VIỆT", g1280(829.0), g1280(402.0) + g1280(28.0) * 0.35, g1280(28.0), true, &tc.primary);
    draw_text_centered(&mut pm, &fonts, "JOHNTRAN • VIETNAMESE WORD ARENA", g1280(830.0), g1280(475.0), g1280(15.0), false, &tc.secondary.a(0.78));
    let _ = pal;
    pm
}

// --- Ghép Chữ (ghepchu.js) ---------------------------------------------------
// Mascot chibi/robot + template fallback vẽ lại đơn giản bằng vector.

fn draw_ghepchu_chibi(pm: &mut Pixmap, fonts: &Fonts, ox: f32, oy: f32) {
    let p = |x: f32, y: f32| (g1280(ox + x), g1280(oy + y));
    let (ex, ey) = p(0.0, 180.0);
    if let Some(e) = ellipse_path(ex, ey, g1280(58.0), g1280(11.0)) {
        fill_path(pm, &e, Rgba(0, 0, 0, 0.25));
    }
    // Giày.
    for (sx, _) in [(-30.0, 0.0), (28.0, 0.0)] {
        let (cx, cy) = p(sx, 168.0);
        if let Some(e) = ellipse_path(cx, cy, g1280(15.0), g1280(8.0)) {
            fill_path(pm, &e, Rgba::from_hex("#264f7a", 1.0));
            stroke_path(pm, &e, Rgba::from_hex("#6bb8e8", 1.0), g1280(2.0));
        }
    }
    // Áo khoác.
    let (cx0, cy0) = p(-52.0, 58.0);
    fill_round_rect(pm, cx0, cy0, g1280(104.0), g1280(118.0), g1280(26.0), Rgba::from_hex("#2a6aa8", 1.0));
    stroke_round_rect(pm, cx0, cy0, g1280(104.0), g1280(118.0), g1280(26.0), Rgba::from_hex("#9dd0ef", 1.0), g1280(2.5));
    // Cổ áo.
    let collar = [(-34.0, 64.0), (0.0, 84.0), (34.0, 64.0), (0.0, 58.0)]
        .iter()
        .map(|(x, y)| p(*x, *y))
        .collect::<Vec<_>>();
    fill_poly(pm, &collar, Rgba::from_hex("#fff9e6", 1.0));
    // Tay.
    let arm = Rgba::from_hex("#2a6aa8", 1.0);
    for (x0, y0, x1, y1) in [(-46.0, 84.0, -66.0, 128.0), (46.0, 84.0, 66.0, 128.0)] {
        let (ax, ay) = p(x0, y0);
        let (bx, by) = p(x1, y1);
        let mut pb = PathBuilder::new();
        pb.move_to(ax, ay);
        pb.line_to(bx, by);
        if let Some(path) = pb.finish() {
            stroke_path(pm, &path, arm, g1280(16.0));
        }
        fill_circle(pm, bx, by, g1280(8.0), &Rgba::from_hex("#f6c49b", 1.0));
    }
    // Mặt + tóc.
    let (fx, fy) = p(0.0, 0.0);
    if let Some(e) = ellipse_path(fx, fy, g1280(46.0), g1280(42.0)) {
        fill_path(pm, &e, Rgba::from_hex("#f6c49b", 1.0));
        stroke_path(pm, &e, Rgba::from_hex("#d99b6c", 1.0), g1280(2.0));
    }
    let (hx, hy) = p(0.0, -28.0);
    if let Some(e) = ellipse_path(hx, hy, g1280(48.0), g1280(30.0)) {
        fill_path(pm, &e, Rgba::from_hex("#2e4a63", 1.0));
    }
    for sx in [-44.0, 44.0] {
        let (tx, ty) = p(sx, -8.0);
        if let Some(e) = ellipse_path(tx, ty, g1280(10.0), g1280(18.0)) {
            fill_path(pm, &e, Rgba::from_hex("#2e4a63", 1.0));
        }
    }
    // Mắt / miệng / má hồng.
    for ex in [-17.0, 17.0] {
        let (cx, cy) = p(ex, -2.0);
        fill_circle(pm, cx, cy, g1280(3.5), &Rgba::from_hex("#2e4a63", 1.0));
        let (bx, by) = p(ex * 1.65, 10.0);
        if let Some(e) = ellipse_path(bx, by, g1280(6.0), g1280(4.0)) {
            fill_path(pm, &e, Rgba(255, 120, 110, 0.5));
        }
    }
    let (mx, my) = p(0.0, 12.0);
    if let Some(a) = arc_path(mx, my, g1280(10.0), std::f32::consts::PI * 0.15, std::f32::consts::PI * 0.85) {
        stroke_path(pm, &a, Rgba::from_hex("#8a4a33", 1.0), g1280(2.5));
    }
    // Biển gỗ "VUA GHÉP CHỮ" — xoay 0.12 rad, chữ vẽ không xoay (góc nhỏ).
    // Tâm biển = translate(73,-120) + tâm rect (46,33.5) xoay 0.12
    //         = (73+41.7, -120+38.8) = (114.7, -81.2) so với gốc mascot.
    let sign_cx = ox + 73.0 + 41.7;
    let sign_cy = oy - 81.2;
    let (scx, scy) = (g1280(sign_cx), g1280(sign_cy));
    fill_rot_rect(pm, scx, scy, g1280(92.0), g1280(67.0), 0.12, Rgba::from_hex("#8b4a24", 1.0));
    fill_rot_rect(pm, scx, scy, g1280(82.0), g1280(57.0), 0.12, Rgba::from_hex("#e7a55a", 1.0));
    draw_text_centered(pm, fonts, "VUA", scx, scy - g1280(4.0), g1280(13.0), true, &Rgba::from_hex("#5a2e18", 1.0));
    draw_text_centered(pm, fonts, "GHÉP CHỮ", scx, scy + g1280(12.0), g1280(12.0), true, &Rgba::from_hex("#5a2e18", 1.0));
}

fn draw_ghepchu_robot(pm: &mut Pixmap, ox: f32, oy: f32) {
    let p = |x: f32, y: f32| (g1280(ox + x), g1280(oy + y));
    let (ex, ey) = p(0.0, 168.0);
    if let Some(e) = ellipse_path(ex, ey, g1280(62.0), g1280(10.0)) {
        fill_path(pm, &e, Rgba(0, 0, 0, 0.25));
    }
    // Lá trang trí.
    for (lx, ly) in [(-78.0, 84.0), (78.0, 64.0)] {
        let (cx, cy) = p(lx, ly);
        if let Some(e) = ellipse_path(cx, cy, g1280(12.0), g1280(5.0)) {
            fill_path(pm, &e, Rgba::from_hex("#8ad98a", 1.0));
        }
    }
    // Chân.
    for fx in [-52.0, 18.0] {
        let (cx, cy) = p(fx, 148.0);
        fill_round_rect(pm, cx, cy, g1280(34.0), g1280(20.0), g1280(6.0), Rgba::from_hex("#7fbef7", 1.0));
        stroke_round_rect(pm, cx, cy, g1280(34.0), g1280(20.0), g1280(6.0), Rgba::from_hex("#4a86c8", 1.0), g1280(2.0));
    }
    // Thân.
    let (bx, by) = p(-58.0, 68.0);
    let mut pb = PathBuilder::new();
    pb.move_to(bx, by);
    pb.line_to(bx + g1280(116.0), by);
    pb.line_to(bx + g1280(116.0), by + g1280(88.0));
    pb.line_to(bx, by + g1280(88.0));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(pm, &path, bx, by, bx, by + g1280(88.0), &[(0.0, Rgba::from_hex("#dff4ff", 1.0)), (1.0, Rgba::from_hex("#8ec7f2", 1.0))]);
        stroke_path(pm, &path, Rgba::from_hex("#4a86c8", 1.0), g1280(2.5));
    }
    let (cx, cy) = p(0.0, 112.0);
    fill_circle(pm, cx, cy, g1280(10.0), &Rgba::from_hex("#2d7fc2", 1.0));
    stroke_circle(pm, cx, cy, g1280(10.0), &Rgba::from_hex("#d8f2ff", 1.0), g1280(2.0));
    fill_circle(pm, cx, cy, g1280(4.0), &Rgba::from_hex("#8ad98a", 1.0));
    // Tay.
    for (x0, y0, x1, y1) in [(-58.0, 92.0, -78.0, 124.0), (58.0, 92.0, 78.0, 124.0)] {
        let (ax, ay) = p(x0, y0);
        let (bx2, by2) = p(x1, y1);
        let mut pb = PathBuilder::new();
        pb.move_to(ax, ay);
        pb.line_to(bx2, by2);
        if let Some(path) = pb.finish() {
            stroke_path(pm, &path, Rgba::from_hex("#bfe6ff", 1.0), g1280(12.0));
        }
        fill_circle(pm, bx2, by2, g1280(7.0), &Rgba::from_hex("#2d7fc2", 1.0));
    }
    // Đầu.
    let (hx, hy) = p(-52.0, -34.0);
    let mut pb = PathBuilder::new();
    pb.move_to(hx, hy);
    pb.line_to(hx + g1280(104.0), hy);
    pb.line_to(hx + g1280(104.0), hy + g1280(74.0));
    pb.line_to(hx, hy + g1280(74.0));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(pm, &path, hx, hy, hx, hy + g1280(74.0), &[(0.0, Rgba::from_hex("#eaf7ff", 1.0)), (1.0, Rgba::from_hex("#a8d8f7", 1.0))]);
        stroke_path(pm, &path, Rgba::from_hex("#4a86c8", 1.0), g1280(2.5));
    }
    for ex in [-56.0, 56.0] {
        let (cx, cy) = p(ex, 2.0);
        fill_circle(pm, cx, cy, g1280(9.0), &Rgba::from_hex("#7fbef7", 1.0));
        stroke_circle(pm, cx, cy, g1280(9.0), &Rgba::from_hex("#4a86c8", 1.0), g1280(2.0));
    }
    // Màn hình mặt.
    let (fx, fy) = p(-36.0, -18.0);
    let mut pb = PathBuilder::new();
    pb.move_to(fx, fy);
    pb.line_to(fx + g1280(72.0), fy);
    pb.line_to(fx + g1280(72.0), fy + g1280(42.0));
    pb.line_to(fx, fy + g1280(42.0));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(pm, &path, fx, fy, fx, fy + g1280(42.0), &[(0.0, Rgba::from_hex("#123a5c", 1.0)), (1.0, Rgba::from_hex("#0a2238", 1.0))]);
        stroke_path(pm, &path, Rgba::from_hex("#2d7fc2", 1.0), g1280(2.0));
    }
    for ex in [-16.0, 16.0] {
        let (cx, cy) = p(ex, 2.0);
        if let Some(a) = arc_path(cx, cy, g1280(7.0), std::f32::consts::PI * 1.1, std::f32::consts::PI * 1.9) {
            stroke_path(pm, &a, Rgba::from_hex("#8ad8ff", 1.0), g1280(3.0));
        }
    }
    let (mx, my) = p(0.0, 10.0);
    if let Some(a) = arc_path(mx, my, g1280(10.0), std::f32::consts::PI * 0.15, std::f32::consts::PI * 0.85) {
        stroke_path(pm, &a, Rgba::from_hex("#8ad8ff", 1.0), g1280(3.0));
    }
    // Ăng-ten.
    let (ax0, ay0) = p(0.0, -34.0);
    let (ax1, ay1) = p(0.0, -52.0);
    let mut pb = PathBuilder::new();
    pb.move_to(ax0, ay0);
    pb.line_to(ax1, ay1);
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, Rgba::from_hex("#4a86c8", 1.0), g1280(3.0));
    }
    let (ax, ay) = p(0.0, -58.0);
    fill_circle(pm, ax, ay, g1280(6.0), &Rgba::from_hex("#8ad98a", 1.0));
    stroke_circle(pm, ax, ay, g1280(6.0), &Rgba::from_hex("#2d7fc2", 1.0), g1280(2.0));
}

fn draw_ghepchu_template(pm: &mut Pixmap, fonts: &Fonts, pal: &Palette, overlay: bool) {
    let a_panel = if overlay { 0.985 } else { 0.34 };
    let a_panel2 = if overlay { 0.985 } else { 0.40 };
    let a_box = if overlay { 0.98 } else { 0.32 };
    let a_board = if overlay { 0.98 } else { 0.40 };
    if !overlay {
        draw_ghepchu_chibi(pm, fonts, 116.0, 223.0);
        draw_ghepchu_robot(pm, 1143.0, 421.0);
    }
    // Panel chính.
    let px = g1280(245.0);
    let py = g1280(25.0);
    let pw = g1280(790.0);
    let ph = g1280(672.0);
    let mut pb = PathBuilder::new();
    pb.move_to(px + g1280(23.0), py);
    pb.line_to(px + pw - g1280(23.0), py);
    pb.line_to(px + pw, py + g1280(23.0));
    pb.line_to(px + pw, py + ph - g1280(23.0));
    pb.line_to(px + pw - g1280(23.0), py + ph);
    pb.line_to(px + g1280(23.0), py + ph);
    pb.line_to(px, py + ph - g1280(23.0));
    pb.line_to(px, py + g1280(23.0));
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path_linear(
            pm,
            &path,
            px,
            py,
            px,
            py + ph,
            &[(0.0, Rgba(13, 35, 62, a_panel)), (1.0, Rgba(8, 28, 51, a_panel2))],
        );
        stroke_path(pm, &path, Rgba::from_hex("#62a8f2", 1.0), g1280(2.0));
    }
    draw_text_centered_shadowed(pm, fonts, "GHÉP CHỮ TIẾNG VIỆT", g1280(640.0), g1280(82.0), g1280(42.0), true, &Rgba::from_hex("#91caff", 1.0));
    draw_text_centered(pm, fonts, "Sắp xếp các mảnh chữ tạo thành từ / ngữ có nghĩa", g1280(640.0), g1280(116.0), g1280(22.0), true, &Rgba::from_hex("#e7f2ff", 1.0));
    // 3 ô thống kê.
    let labels = ["THỜI GIAN", "ĐIỂM", "CHUỖI ĐÚNG"];
    for (i, label) in labels.iter().enumerate() {
        let bx = g1280(305.0 + i as f32 * 229.0);
        let by = g1280(132.0);
        fill_round_rect(pm, bx, by, g1280(211.0), g1280(73.0), g1280(16.0), Rgba(4, 20, 41, a_box));
        stroke_round_rect(pm, bx, by, g1280(211.0), g1280(73.0), g1280(16.0), Rgba::from_hex("#4f95d9", 1.0), g1280(1.6));
        draw_text_centered(pm, fonts, label, bx + g1280(105.5), g1280(157.0), g1280(16.0), true, &Rgba::from_hex("#aebed1", 1.0));
    }
    draw_text_centered(pm, fonts, "CÁC MẢNH CHỮ CẦN GHÉP", g1280(640.0), g1280(250.0), g1280(27.0), true, &Rgba::from_hex("#8fc6ff", 1.0));
    let mut pb = PathBuilder::new();
    pb.move_to(g1280(295.0), g1280(260.0));
    pb.line_to(g1280(985.0), g1280(260.0));
    if let Some(path) = pb.finish() {
        stroke_path(pm, &path, Rgba::from_hex("#5a9bd9", 1.0), g1280(1.4));
    }
    // Bảng mẹo chơi.
    let bx = g1280(273.0);
    let by = g1280(468.0);
    fill_round_rect(pm, bx, by, g1280(735.0), g1280(90.0), g1280(19.0), Rgba(4, 23, 44, a_board));
    stroke_round_rect(pm, bx, by, g1280(735.0), g1280(90.0), g1280(19.0), Rgba::from_hex("#5ba4e9", 1.0), g1280(1.2));
    draw_text(pm, fonts, "MẸO CHƠI:", g1280(291.0), g1280(505.0), g1280(25.0), true, &Rgba::from_hex("#ffbf32", 1.0));
    crate::theme::draw_text_max(pm, fonts, fam(false), "Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!", g1280(291.0), g1280(533.0), g1280(19.0), Rgba::from_hex("#e7f2ff", 1.0), "left", Some(g1280(695.0)));
    draw_text_centered_shadowed(pm, fonts, "Gõ đáp án vào chat • skip bỏ qua (-5s) • stop để dừng", g1280(640.0), g1280(680.0), g1280(21.0), true, &Rgba::from_hex("#eef5ff", 1.0));
    // Vòng avatar + pill phiên bản.
    stroke_circle(pm, g1280(120.0), g1280(450.0), g1280(48.0), &Rgba::from_hex("#efbd35", 1.0), g1280(4.0));
    let vx = g1280(498.0);
    let vy = g1280(722.0);
    fill_round_rect(pm, vx, vy, g1280(286.0), g1280(42.0), g1280(21.0), Rgba(7, 25, 49, if overlay { 0.98 } else { 0.38 }));
    stroke_round_rect(pm, vx, vy, g1280(286.0), g1280(42.0), g1280(21.0), Rgba::from_hex("#60a8ef", 1.0), g1280(1.5));
    // 3 mảnh puzzle trang trí.
    for (px, py, color) in [
        (68.0, 66.0, "#55b9ff"),
        (1205.0, 64.0, "#f4b93c"),
        (1130.0, 656.0, "#aa8aff"),
    ] {
        fill_rot_rect(pm, g1280(px), g1280(py), g1280(26.0), g1280(26.0), -0.22, Rgba::from_hex(color, 1.0));
    }
    let _ = pal;
}

fn render_ghepchu(spec: &Value) -> Pixmap {
    let fonts = Fonts::load();
    let mut pal = aurora_palette();
    let tc = pal.randomize_text(render_seed());
    let w = WIDTH as f32;
    let h = g1280(780.0);
    let mut pm = new_pixmap(WIDTH, h as u32);
    paint_aurora_background_opts(
        &mut pm,
        WIDTH,
        h as u32,
        &BgOptions { veil_alpha: [0.12, 0.17, 0.25], vignette_alpha: 0.18, aurora_strength: 0.16 },
    );
    // Ảnh template (nếu có file local) — JS: template + overlay; không có → fallback.
    let mut has_template = false;
    if let Ok(img) = load_local_image("assets/games/ghepchu-template.jpg") {
        let resized = image::imageops::resize(&img, WIDTH, h as u32, image::imageops::FilterType::Lanczos3);
        blend_image(&mut pm, &resized, 0, 0, 0.58);
        has_template = true;
    }
    draw_ghepchu_template(&mut pm, &fonts, &pal, has_template);

    let status = get_str(spec, "status").unwrap_or("active");
    let remaining = get_i64(spec, "remainingSeconds", 0);
    let score = get_i64(spec, "score", 0);
    let streak = get_i64(spec, "streak", 0);
    let correct = get_i64(spec, "correct", 0);
    let skipped = get_i64(spec, "skipped", 0);
    let player_name = get_str(spec, "playerName").unwrap_or("Người chơi");
    let version = get_str(spec, "version").unwrap_or("1.0.2");
    let bot_name = get_str(spec, "botName").unwrap_or("JOHNTRAN");
    let letters = get_str(spec, "letters").unwrap_or("");
    let clue = get_str(spec, "clue").unwrap_or("Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!");

    // Giá trị 3 ô thống kê.
    let stat_values: [(&str, Rgba, f32); 3] = [
        (&format!("{remaining}s"), if remaining <= 15 { Rgba::from_hex("#ff8752", 1.0) } else { Rgba::from_hex("#95caff", 1.0) }, 150.0),
        (&format!("{score} điểm"), Rgba::from_hex("#ffc13f", 1.0), 166.0),
        (&format!("x{streak}"), Rgba::from_hex("#ff8b37", 1.0), 140.0),
    ];
    for (i, (text, color, max_w)) in stat_values.iter().enumerate() {
        let cx = g1280(410.0 + i as f32 * 230.0);
        fill_rect(&mut pm, cx - g1280(*max_w) / 2.0, g1280(163.0), g1280(*max_w), g1280(40.0), Rgba(13, 28, 49, 0.48));
        draw_text_centered_shadowed(&mut pm, &fonts, text, cx, g1280(193.0), g1280(29.0), true, color);
    }

    // Vùng mảnh chữ / kết quả.
    fill_rect(&mut pm, g1280(315.0), g1280(312.0), g1280(650.0), g1280(108.0), Rgba(16, 32, 58, 0.42));
    if status == "active" {
        let chars: Vec<char> = letters.chars().take(14).collect();
        let n = chars.len();
        if n > 0 {
            let gap = g1280(if n > 9 { 7.0 } else { 12.0 });
            let size = g1280(76.0f32.min(((650.0 - (if n > 9 { 7.0 } else { 12.0 }) * (n as f32 - 1.0)) / n as f32).floor()));
            let total = n as f32 * size + (n as f32 - 1.0) * gap;
            let start_x = g1280(640.0) - total / 2.0;
            let tile_y = g1280(325.0);
            let tile_h = g1280(76.0);
            for (i, ch) in chars.iter().enumerate() {
                let x = start_x + i as f32 * (size + gap);
                let marked = ch.is_uppercase();
                let mut pb = PathBuilder::new();
                pb.move_to(x + g1280(6.0), tile_y);
                pb.line_to(x + size - g1280(6.0), tile_y);
                pb.line_to(x + size, tile_y + g1280(6.0));
                pb.line_to(x + size, tile_y + tile_h - g1280(6.0));
                pb.line_to(x + size - g1280(6.0), tile_y + tile_h);
                pb.line_to(x + g1280(6.0), tile_y + tile_h);
                pb.line_to(x, tile_y + tile_h - g1280(6.0));
                pb.line_to(x, tile_y + g1280(6.0));
                pb.close();
                if let Some(path) = pb.finish() {
                    fill_path_linear(
                        &mut pm,
                        &path,
                        x,
                        tile_y,
                        x,
                        tile_y + tile_h,
                        &[(0.0, Rgba::from_hex("#194a78", 1.0)), (1.0, Rgba::from_hex("#0e2c50", 1.0))],
                    );
                    stroke_path(&mut pm, &path, if marked { Rgba::from_hex("#eeb53b", 1.0) } else { Rgba::from_hex("#5da9ef", 1.0) }, g1280(2.2));
                }
                let letter_size = g1280(34.0f32.min(size * 0.54 / (750.0 / 1280.0)));
                draw_text_centered(
                    &mut pm,
                    &fonts,
                    &ch.to_string(),
                    x + size / 2.0,
                    tile_y + tile_h / 2.0 + letter_size * 0.35,
                    letter_size,
                    true,
                    &if marked { Rgba::from_hex("#ffc13f", 1.0) } else { Rgba::from_hex("#f4f8ff", 1.0) },
                );
            }
        }
    } else {
        let title = if status == "finished" { "HẾT GIỜ!" } else { "ĐÃ DỪNG VÁN" };
        draw_text_centered_shadowed(&mut pm, &fonts, title, g1280(640.0), g1280(355.0), g1280(34.0), true, &tc.primary);
        draw_text_centered(&mut pm, &fonts, &format!("Đúng {correct} câu • Bỏ qua {skipped} câu"), g1280(640.0), g1280(391.0), g1280(21.0), true, &tc.secondary);
    }

    // Avatar + tên người chơi (monogram khi không có file local).
    let avatar_path = get_str(spec, "requesterAvatarUrl").filter(|u| {
        u.starts_with('/') || u.starts_with("assets/") || u.starts_with("theme/") || u.ends_with(".jpg") || u.ends_with(".png")
    });
    // Chỉ dùng file local: URL Zalo (http) không tải được trong canvas.
    let local_path = avatar_path.filter(|u| !u.starts_with("http"));
    draw_avatar(&mut pm, &fonts, g1280(120.0), g1280(450.0), g1280(84.0), player_name, local_path);
    stroke_circle(&mut pm, g1280(120.0), g1280(450.0), g1280(43.0), &Rgba::from_hex("#f4bd36", 1.0), g1280(4.0));
    fill_rect(&mut pm, g1280(38.0), g1280(500.0), g1280(164.0), g1280(43.0), Rgba(16, 35, 61, 0.46));
    crate::theme::draw_text_max(&mut pm, &fonts, fam(true), player_name, g1280(120.0), g1280(534.0), g1280(27.0), tc.primary, "center", Some(g1280(170.0)));
    let pill_x = g1280(47.0);
    let pill_y = g1280(548.0);
    fill_round_rect(&mut pm, pill_x, pill_y, g1280(146.0), g1280(36.0), g1280(18.0), Rgba::from_hex("#3b9fe9", 1.0));
    draw_text_centered(&mut pm, &fonts, "NGƯỜI CHƠI", g1280(120.0), g1280(566.0) + g1280(15.0) * 0.35, g1280(15.0), true, &tc.secondary);

    // Footer phiên bản.
    fill_rect(&mut pm, g1280(515.0), g1280(729.0), g1280(260.0), g1280(27.0), Rgba(11, 29, 51, 0.42));
    draw_text_centered(&mut pm, &fonts, &format!("▣ {version}"), g1280(568.0), g1280(750.0), g1280(19.0), true, &tc.secondary);
    draw_text_centered(&mut pm, &fonts, "•", g1280(640.0), g1280(749.0), g1280(20.0), true, &Rgba::from_hex("#ffc13f", 1.0));
    crate::theme::draw_text_max(&mut pm, &fonts, fam(true), &format!("◉ {bot_name}"), g1280(710.0), g1280(750.0), g1280(18.0), tc.secondary, "center", Some(g1280(130.0)));
    let _ = clue;
    let _ = w;
    pm
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    use serde_json::json;

    fn png_size(bytes: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(bytes).expect("decode png");
        img.dimensions()
    }

    #[test]
    fn menu_grid_renders_750x527() {
        let spec = json!({
            "type": "menu",
            "requesterName": "Quang Tran",
            "botVersion": "v1.0.0",
            "prefix": "/",
            "totalCommands": 64,
            "commands": [
                {"name": "Info", "usage": "2 lệnh", "category": "Thông tin tài khoản", "slug": "info"},
                {"name": "Utility", "usage": "6 lệnh", "category": "Tiện ích dùng chung", "slug": "public"},
                {"name": "Music", "usage": "2 lệnh", "category": "Nghe nhạc trực tuyến", "slug": "music"},
                {"name": "Game", "usage": "4 lệnh", "category": "Trò chơi giải trí", "slug": "game"},
                {"name": "Tools", "usage": "4 lệnh", "category": "Tự động hóa tác vụ", "slug": "tools"},
                {"name": "Anti", "usage": "24 lệnh", "category": "Bảo vệ nhóm", "slug": "anti"},
                {"name": "Group", "usage": "3 lệnh", "category": "Quản lý thành viên", "slug": "manager"},
                {"name": "Admin", "usage": "9 lệnh", "category": "Quản trị bot", "slug": "admin"},
                {"name": "Bot", "usage": "6 lệnh", "category": "Theo dõi bot", "slug": "mybot"},
                {"name": "Special", "usage": "4 lệnh", "category": "Lệnh đặc biệt", "slug": "hidden"}
            ]
        });
        let png = dispatch(&spec).expect("menu");
        assert_eq!(png_size(&png), (750, 527));
    }

    /// Thẻ /checkapi: Aurora Flat, nền phẳng #0a0f1a, chiều cao động
    /// theo số check, đủ 4 trạng thái badge (OK/WARN/FAIL/CHƯA CẤU HÌNH).
    #[test]
    fn checkapi_card_renders_flat_theo_spec() {
        let spec = json!({
            "type": "checkapi-card",
            "filter": "all",
            "checks": [
                {"group": "AI", "name": "OpenAI", "usedBy": "/ask", "status": "ok", "ms": 120, "detail": "200 OK"},
                {"group": "AI", "name": "Gemini", "usedBy": "/ask", "status": "warn", "ms": 300, "detail": "HTTP 401"},
                {"group": "AI", "name": "KLIPY", "usedBy": "/gif", "status": "nokey", "ms": 0, "detail": "NO KEY"},
                {"group": "Media", "name": "SoundCloud", "usedBy": "/scl", "status": "fail", "ms": 5000, "detail": "TIMEOUT 5s"}
            ]
        });
        let png = dispatch(&spec).expect("checkapi-card");
        let (w, h) = png_size(&png);
        assert_eq!(w, 750);
        assert!(h > 300, "thẻ 4 check phải cao hơn 300px, thực tế {h}");
        // Góc (0,0) phải là nền phẳng #0a0f1a.
        let img = image::load_from_memory(&png).expect("decode png").to_rgba8();
        let px = img.get_pixel(0, 0);
        assert_eq!((px[0], px[1], px[2]), (0x0a, 0x0f, 0x1a));
        // Alias snake_case vẽ cùng loại thẻ.
        let spec2 = json!({"type": "checkapi_card", "filter": "ai", "checks": []});
        let png2 = dispatch(&spec2).expect("checkapi_card");
        assert_eq!(png_size(&png2).0, 750);
    }

    /// Thẻ /checkapi cao thêm khi thêm check (chiều cao động, không
    /// cắt dòng khi đủ 23 check + provider thêm).
    #[test]
    fn checkapi_card_cao_dan_theo_so_check() {
        let mk = |n: usize| {
            let checks: Vec<Value> = (0..n)
                .map(|i| {
                    json!({"group": "Media", "name": format!("API{i}"), "usedBy": "/x", "status": "ok", "ms": 10, "detail": "200 OK"})
                })
                .collect();
            json!({"type": "checkapi-card", "filter": "media", "checks": checks})
        };
        let h2 = png_size(&dispatch(&mk(2)).expect("2 check")).1;
        let h6 = png_size(&dispatch(&mk(6)).expect("6 check")).1;
        assert!(h6 > h2, "6 check phải cao hơn 2 check ({h2} -> {h6})");
    }

    /// Màu hex cố định có xuất hiện trong vùng (x0..x1, y0..y1) của
    /// ảnh PNG không (chữ vẽ đặc → pixel lõi của nét chữ khớp đúng
    /// hex; viền AA bị pha nên không tính).
    fn has_color_in_region(png: &[u8], hex: &str, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
        let img = image::load_from_memory(png).expect("decode png").to_rgba8();
        let (r, g, b) = (
            u8::from_str_radix(&hex[1..3], 16).unwrap(),
            u8::from_str_radix(&hex[3..5], 16).unwrap(),
            u8::from_str_radix(&hex[5..7], 16).unwrap(),
        );
        for y in y0..y1 {
            for x in x0..x1 {
                let px = img.get_pixel(x, y);
                if px[0] == r && px[1] == g && px[2] == b {
                    return true;
                }
            }
        }
        false
    }

    /// "Aurora Flat" (menuStyle 7): menu 10 nhóm/81 lệnh render đúng khổ
    /// 750x527, nền phẳng #0a0f1a; màu chữ tiêu đề NGẪU NHIÊN theo seed
    /// (user 2026-12-05 19:05) — header "JOHNTRAN-RS" luôn accent
    /// #62dcff bold, tên nhóm/phụ đổi màu theo lần render trong bảng
    /// Aurora. Nền/panel giữ nguyên: góc (0,0) vẫn #0a0f1a.
    #[test]
    fn menu_flat_style7_render_750x527_mau_chu_random() {
        let spec = json!({
            "type": "menu",
            "menuStyle": 7,
            "requesterName": "Wuang",
            "botVersion": "v1.0.0",
            "prefix": "/",
            "totalCommands": 81,
            "commands": [
                {"name": "Info", "usage": "2 lệnh", "category": "Thông tin tài khoản & hướng dẫn", "slug": "info"},
                {"name": "Utility", "usage": "10 lệnh", "category": "Tiện ích dùng chung cho mọi người", "slug": "public"},
                {"name": "Music", "usage": "2 lệnh", "category": "Tìm kiếm và nghe nhạc", "slug": "music"},
                {"name": "Game", "usage": "5 lệnh", "category": "Trò chơi giải trí", "slug": "game"},
                {"name": "Tools", "usage": "7 lệnh", "category": "Tự động hóa tác vụ", "slug": "tools"},
                {"name": "Anti", "usage": "24 lệnh", "category": "Bảo vệ nhóm và chống spam", "slug": "anti"},
                {"name": "Group", "usage": "3 lệnh", "category": "Quản lý thành viên và tin nhắn", "slug": "manager"},
                {"name": "Admin", "usage": "8 lệnh", "category": "Lệnh dành cho quản trị viên", "slug": "admin"},
                {"name": "Bot", "usage": "8 lệnh", "category": "Theo dõi và điều khiển hoạt động bot", "slug": "mybot"},
                {"name": "Special", "usage": "12 lệnh", "category": "Các lệnh đặc biệt, không hiển thị", "slug": "hidden"}
            ]
        });
        let png1 = dispatch(&spec).expect("menu flat");
        assert_eq!(png_size(&png1), (750, 527));
        // Góc (0,0) phải là nền phẳng #0a0f1a (Aurora cũ có ảnh/glow nên
        // góc không phải màu đặc này).
        let img = image::load_from_memory(&png1).expect("decode png").to_rgba8();
        let px = img.get_pixel(0, 0);
        assert_eq!(
            (px[0], px[1], px[2]),
            (0x0a, 0x0f, 0x1a),
            "goc (0,0) phai la nen phang #0a0f1a, got {:?}",
            px
        );
        // Vùng tiêu đề (x 70..400, y 15..60 — "JOHNTRAN-RS" + dòng phụ,
        // không gồm đồng hồ góc phải): 10 lần render đều phải có chữ
        // accent #62dcff (header brand luôn nhấn mạnh), và 10 lần
        // render KHÔNG được byte-identical (màu random đổi theo seed).
        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        seen.insert(png1);
        for _ in 0..10 {
            let png = dispatch(&spec).expect("menu flat lap lai");
            assert!(
                has_color_in_region(&png, "#62dcff", 70, 15, 400, 60),
                "tieu de menu Flat phai co header JOHNTRAN-RS accent #62dcff"
            );
            seen.insert(png);
        }
        assert!(
            seen.len() > 1,
            "10 lan render menu Flat phai co hon 1 mau (random theo seed)"
        );
        // "flat": true cũng bật Flat (đường dùng cho media/mybank/tutien).
        let mut spec_flat = spec.clone();
        let obj = spec_flat.as_object_mut().unwrap();
        obj.remove("menuStyle");
        obj.insert("flat".into(), json!(true));
        let png3 = dispatch(&spec_flat).expect("menu flat=true");
        assert_eq!(png_size(&png3), (750, 527));
        assert!(
            has_color_in_region(&png3, "#62dcff", 70, 15, 400, 60),
            "\"flat\": true cung phai co header JOHNTRAN-RS accent #62dcff"
        );
    }

    /// Token style 7 + cờ bật Flat (menuStyle 7 / "flat": true); thiếu
    /// cả hai → Aurora cũ (mặc định 1).
    #[test]
    fn menu_style_7_aurora_flat_tokens_va_co_bat() {
        let st = crate::menu_style::menu_style(7);
        assert_eq!(st.name, "Aurora Flat");
        assert_eq!(st.cols, 3);
        assert_eq!(st.card_h, 74.0);
        assert_eq!(crate::menu_style::MENU_STYLE_COUNT, 7);
        assert!(crate::menu_style::flat_enabled(&json!({"menuStyle": 7})));
        assert!(crate::menu_style::flat_enabled(&json!({"flat": true})));
        assert!(!crate::menu_style::flat_enabled(&json!({})));
        assert!(!crate::menu_style::flat_enabled(&json!({"menuStyle": 1})));
        assert_eq!(crate::menu_style::menu_style_id(&json!({})), 1);
        assert_eq!(crate::menu_style::menu_style_id(&json!({"menuStyle": 7})), 7);
    }

    /// Media-card Flat (như /scl): có ảnh bìa thật + AFK không ảnh đều
    /// render đúng khổ, render 2 lần byte-identical (không có đồng hồ).
    #[test]
    fn media_card_flat_render_750x527_va_on_dinh() {
        let dir = std::env::temp_dir();
        let path = dir.join("media-card-flat-test.png");
        let img = image::RgbaImage::from_pixel(100, 80, image::Rgba([200, 40, 60, 255]));
        img.save(&path).expect("ghi png test");
        let spec = json!({
            "type": "media-card", "flat": true,
            "title": "Hi Roller", "subtitle": "Maaly Raw · 3:24",
            "imagePath": path.to_string_lossy(),
            "source": "SOUNDCLOUD", "footer": "Gõ 1/2/3 để chọn bài"
        });
        let png1 = dispatch(&spec).expect("media flat");
        assert_eq!(png_size(&png1), (750, 527));
        let png2 = dispatch(&spec).expect("media flat lan 2");
        assert_eq!(png1, png2, "media Flat render 2 lần phải giống hệt nhau");
        let _ = std::fs::remove_file(&path);
        // AFK không ảnh, bật bằng menuStyle 7.
        let spec = json!({
            "type": "media-card", "menuStyle": 7,
            "title": "Quang đã bật AFK", "subtitle": "Lý do: đang bận họp",
            "source": "AFK", "footer": "AFK từ 07:00"
        });
        let png = dispatch(&spec).expect("media flat afk");
        assert_eq!(png_size(&png), (750, 527));
    }

    /// Mybank Flat: đúng khổ 1080x2160 và khác bản Aurora (viền hairline
    /// + mono thay viền accent 5px + sans).
    #[test]
    fn mybank_flat_render_dung_kich_thuoc_va_khac_aurora() {
        let spec = json!({"type": "mybank", "template": 1, "flat": true});
        let png = dispatch(&spec).expect("mybank flat");
        assert_eq!(png_size(&png), (1080, 2160));
        let spec2 = json!({"type": "mybank", "template": 1});
        let png2 = dispatch(&spec2).expect("mybank aurora");
        assert_ne!(png, png2, "mybank Flat phải khác Aurora");
    }

    /// TT hoso Flat: đúng khổ 750x1020, nền phẳng #0a0f1a dưới banner,
    /// render 2 lần byte-identical (màu cố định, không randomize_text).
    #[test]
    fn tutien_hoso_flat_render_750x1020_va_on_dinh() {
        let hoso = json!({
            "type": "tutien", "kind": "hoso", "flat": true,
            "data": { "name": "Wuang", "realm": "Kim Đan", "tier": 3,
                      "exp": 1240, "exp_max": 1800, "linh_can": "Hỏa Linh Căn",
                      "dao_hieu": "Huyền Nguyệt", "linh_thach": 1250,
                      "luc_chien": 12450, "vip": 12 },
            "rows": [], "lines": [],
        });
        let png1 = dispatch(&hoso).expect("tutien hoso flat");
        assert_eq!(png_size(&png1), (750, 1020));
        let png2 = dispatch(&hoso).expect("tutien hoso flat lan 2");
        assert_eq!(png1, png2, "hoso Flat render 2 lần phải giống hệt nhau");
        // Điểm giữa vùng nền dưới banner (y=440, giữa gạch vàng 427 và
        // panel đầu 448) phải là nền phẳng #0a0f1a.
        let img = image::load_from_memory(&png1).expect("decode png").to_rgba8();
        let px = img.get_pixel(375, 440);
        assert_eq!(
            (px[0], px[1], px[2]),
            (0x0a, 0x0f, 0x1a),
            "nen duoi banner phai la #0a0f1a, got {:?}",
            px
        );
    }

    #[test]
    fn menu_cmds_for_khop_registry_76_lenh() {
        // Bảng chip/badge phải khớp registry thật (77 lệnh trừ "menu" = 76):
        // UTILITY 8 (có /mybank), GAME 5 (có /tt),
        // BOT 10 (có /style + /prefix + /setprefix), TOOLS 6 (có /checkapi), HIDDEN 8 (có ask/gif/meme/pin),
        // ADMIN 8 (không có "menu" ảo).
        // Đổi registry thì sửa cả bảng này (xem menu_cmds_for).
        let slugs = [
            ("info", 2),
            ("public", 8),
            ("music", 2),
            ("game", 5),
            ("tools", 6),
            ("anti", 24),
            ("manager", 3),
            ("admin", 8),
            ("bot", 10),
            ("hidden", 8),
        ];
        let mut total = 0usize;
        for (slug, want) in slugs {
            let cmds = menu_cmds_for(slug);
            assert_eq!(cmds.len(), want, "nhóm {slug} lệch");
            total += cmds.len();
            // Sắp theo tên như collect_menu_groups, không trùng tên.
            let names: Vec<&str> = cmds.iter().map(|c| c.name).collect();
            let mut sorted = names.clone();
            sorted.sort();
            assert_eq!(names, sorted, "nhóm {slug} chưa sắp theo tên");
            let mut dedup = names.clone();
            dedup.sort();
            dedup.dedup();
            assert_eq!(names.len(), dedup.len(), "nhóm {slug} trùng tên");
        }
        assert_eq!(total, 76);
        assert_eq!(menu_cmds_for("test").len(), 0);
        let has = |slug: &str, name: &str| {
            menu_cmds_for(slug).iter().any(|c| c.name == name)
        };
        assert!(has("public", "mybank"), "thiếu /mybank ở Utility");
        assert!(has("game", "tt"), "thiếu /tt ở Game");
        assert!(has("bot", "style"), "thiếu /style ở Bot");
        assert!(has("hidden", "ask") && has("hidden", "gif"));
        assert!(has("hidden", "meme") && has("hidden", "pin"));
        assert!(has("tools", "checkapi"), "thiếu /checkapi ở Tools");
        assert!(!has("admin", "menu"), "nhóm admin không được có lệnh menu ảo");
        // Badge folder: public bắt đầu bằng afk (role 2) nên badge QTV BOT.
        assert_eq!(folder_role("public"), 2);
        assert_eq!(folder_role("game"), 0);
    }


    #[test]
    fn stk_categories_renders_10_muc_750x506() {
        let cats: Vec<_> = (1..=10u32)
            .map(|i| {
                let (first, last) = ((i - 1) * 20 + 1, i * 20);
                json!({"id": i, "name": format!("Mục {i}"), "first": first, "last": last,
                       "examples": "Tai mèo, Tức giận, …"})
            })
            .collect();
        let spec = json!({
            "type": "stk-categories",
            "totalFrames": 188,
            "categories": cats,
            "footerLeft": "Xem chi tiết mục: stk dis muc <1-10> (Ví dụ: stk dis muc 1)",
            "footerRight": "Ghép khung: stk dis <1-168> (Ví dụ: stk dis 1)"
        });
        let png = dispatch(&spec).expect("stk-categories");
        // header 96 + 4 hàng × (74+12) + footer 66 = 506.
        assert_eq!(png_size(&png), (750, 506));
    }

    /// Tiêu đề /stk (bảng mục) NGẪU NHIÊN theo seed (user 2026-12-05
    /// 19:05): dải tiêu đề (y 20..55) luôn có chữ màu trong bảng Aurora
    /// (title dùng tc.accent), và 10 lần render KHÔNG được byte-identical.
    #[test]
    fn stk_categories_tieu_de_mau_random() {
        let cats: Vec<_> = (1..=10u32)
            .map(|i| {
                let (first, last) = ((i - 1) * 20 + 1, i * 20);
                json!({"id": i, "name": format!("Mục {i}"), "first": first, "last": last,
                       "examples": "Tai mèo, Tức giận, …"})
            })
            .collect();
        let spec = json!({
            "type": "stk-categories",
            "totalFrames": 188,
            "categories": cats,
            "footerLeft": "Xem chi tiết mục: stk dis muc <1-10> (Ví dụ: stk dis muc 1)",
            "footerRight": "Ghép khung: stk dis <1-168> (Ví dụ: stk dis 1)"
        });
        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        for _ in 0..10 {
            let png = dispatch(&spec).expect("stk-categories lap lai");
            // Tiêu đề phải có chữ màu trong bảng Aurora cho phép.
            let has_palette = crate::theme::RANDOM_TEXT_COLORS
                .iter()
                .any(|c| has_color_in_region(&png, c, 0, 20, 750, 55));
            assert!(
                has_palette,
                "tieu de /stk phai co mau chu trong bang Aurora"
            );
            seen.insert(png);
        }
        assert!(
            seen.len() > 1,
            "10 lan render /stk phai co hon 1 mau (random theo seed)"
        );
    }

    #[test]
    fn stk_category_renders_5x4_750x878_va_thieu_preview() {
        let frames: Vec<_> = (1..=20u32)
            .map(|i| json!({"id": i, "name": format!("Khung {i}"), "previewPath": ""}))
            .collect();
        let spec = json!({
            "type": "stk-category",
            "categoryId": 1,
            "categoryName": "Anime & Biểu Cảm",
            "first": 1, "last": 20, "page": 1, "totalPages": 1,
            "frames": frames,
            "footerLeft": "Ghép khung: stk dis <số> (Ví dụ: stk dis 1)",
            "footerRight": "Xem các mục khác: stk dis"
        });
        let png = dispatch(&spec).expect("stk-category");
        // header 100 + 4 hàng × (168+10) + footer 66 = 878. Thiếu
        // previewPath vẫn render (số khung thay ảnh) — không crash.
        assert_eq!(png_size(&png), (750, 878));
    }

    #[test]
    #[test]
    fn stk_get_result_renders_3_khung_750x228() {
        let spec = json!({
            "type": "stk-get-result",
            "added": 3,
            "total": 203,
            "remaining": 584,
            "frames": [
                {"id": 201, "name": "Jack Skellington (Base)", "category": "Mục mới: L'Étrange Noël de monsieur Jack"},
                {"id": 202, "name": "Arcane Rune", "category": "Arcane"},
                {"id": 203, "name": "Neko Dance", "category": "Anime & Biểu Cảm"}
            ],
            "newCategories": [{"id": 11, "name": "Arcane"}]
        });
        let png = dispatch(&spec).expect("stk-get-result");
        // header 96 + 3 hàng × 26 + footer 54 = 228.
        assert_eq!(png_size(&png), (750, 228));
    }

    #[test]
    fn stk_top_renders_3_khung_750x228_va_rong_750x150() {
        let spec = json!({
            "type": "stk-top",
            "total": 14,
            "entries": [
                {"id": 3, "name": "Dismay - Hoang mang", "count": 9},
                {"id": 12, "name": "Khung 12", "count": 3},
                {"id": 5, "name": "Radiating Energy - Hào quang tím", "count": 2}
            ]
        });
        let png = dispatch(&spec).expect("stk-top");
        // header 96 + 3 hàng × 26 + footer 54 = 228.
        assert_eq!(png_size(&png), (750, 228));
        let empty = json!({"type": "stk-top", "total": 0, "entries": []});
        let png2 = dispatch(&empty).expect("stk-top rong");
        // header 96 + 1 hàng × 26 + footer 54 = 176.
        assert_eq!(png_size(&png2), (750, 176));
    }

    #[test]
    fn stk_notice_renders_3_dong_750x228() {
        let spec = json!({
            "type": "stk-notice",
            "title": "RANDOM MÀU: TẮT",
            "lines": [
                "Chế độ đổi màu khung ngẫu nhiên đang TẮT trong nhóm này.",
                "Khung giữ màu gốc như hiện tại.",
                "Bật: /stk random mau on (chỉ admin bot)."
            ],
            "footer": "/stk random vẫn chạy bình thường."
        });
        let png = dispatch(&spec).expect("stk-notice");
        // header 96 + 3 dòng × 26 + footer 54 = 228.
        assert_eq!(png_size(&png), (750, 228));
    }

    #[test]
    fn anti_panel_renders_21_toggles_mixed_states() {
        // 21 mục theo đúng thứ tự anti::MENU_ITEMS; 3 mục BẬT như ảnh mẫu
        // (ghost, mã QR, nội dung nhạy cảm) — công tắc phải xanh, còn lại xám.
        let tones = [
            "#138fe5", "#a94ce5", "#f18b1c", "#08aeba", "#138fe5", "#e83f9e", "#08aeba",
            "#4d9c77", "#e4b91e", "#e83f9e", "#a94ce5", "#e83f9e", "#e83f9e", "#e4b91e",
            "#f18b1c", "#f18b1c", "#138fe5", "#08aeba", "#a94ce5", "#e83f9e", "#a94ce5",
        ];
        let icons = [
            "ID", "✎", "FILE", "GIF", "INV", "JOIN", "URL", "MAP", "BUG", "IMG", "QR", "❤",
            "18+", "SP", "ST", "LAG", "TAG", "VID", "VOX", "TXT", "↶",
        ];
        let labels = [
            "Chặn card",
            "Chặn doodle",
            "Chặn file",
            "Chặn GIF",
            "Chặn mời bot",
            "Chặn vào lại",
            "Chặn link",
            "Chặn vị trí",
            "Chặn bug lặt vặt",
            "Chặn ảnh",
            "Chặn mã QR",
            "Chặn spam thả cảm xúc",
            "Chặn nội dung nhạy cảm",
            "Chặn spam",
            "Chặn sticker",
            "Chặn sticker lag",
            "Chặn tag ẩn",
            "Chặn video",
            "Chặn voice",
            "Chặn từ cấm",
            "Chặn ghost",
        ];
        let items: Vec<Value> = (0..21)
            .map(|i| {
                let enabled = i == 10 || i == 12 || i == 20;
                json!({
                    "label": labels[i],
                    "tag": if i == 5 { "/antijoin" } else { "Chặn thử" },
                    "icon": icons[i],
                    "tone": tones[i],
                    "enabled": enabled,
                })
            })
            .collect();
        let spec = json!({
            "type": "anti-panel",
            "requesterName": "Quang Tran",
            "botVersion": "1.0.0",
            "enabledCount": 3,
            "items": items,
        });
        let png = dispatch(&spec).expect("anti-panel");
        assert!(!png.is_empty());
        // 11 hàng: 24 + 116 + 16 + 11*62 + 10*10 + 16 + 34 + 18 = 1006.
        assert_eq!(png_size(&png), (750, 1006));

        // Công tắc BẬT (#1f9cf0) phải xanh ở đúng dòng BẬT, dòng TẮT
        // không có pixel xanh — đếm CHỈ trong vùng công tắc từng dòng.
        let img = image::load_from_memory(&png).expect("decode png").to_rgba8();
        let toggles = count_toggle_blue(&img, 21);
        for i in [10usize, 12, 20] {
            assert!(
                toggles[i] > 100,
                "dong BAT {i} phai co pixel xanh trong cong tac, got {}",
                toggles[i]
            );
        }
        for (i, n) in toggles.iter().enumerate() {
            if ![10usize, 12, 20].contains(&i) {
                assert_eq!(*n, 0, "dong TAT {i} khong duoc co pixel xanh");
            }
        }

        // Glyph trắng trên chip icon đầu tiên (vùng 36..80 x 165..209):
        // chip nền #138fe5 không có pixel gần trắng nên đếm này chỉ
        // trúng glyph "ID" — kiểm tra icon vẽ được chứ không trống.
        let mut white = 0usize;
        for y in 165..209 {
            for x in 36..80 {
                let p = img.get_pixel(x, y);
                if p[0] > 230 && p[1] > 230 && p[2] > 230 {
                    white += 1;
                }
            }
        }
        assert!(white > 20, "icon chip phai co glyph trang, got {white}");
    }

    #[test]
    fn anti_panel_all_off_has_no_blue_toggle() {
        let items: Vec<Value> = (0..3)
            .map(|i| {
                json!({
                    "label": format!("Mục {i}"),
                    "tag": "tag",
                    "icon": "ID",
                    "tone": "#138fe5",
                    "enabled": false,
                })
            })
            .collect();
        let spec = json!({ "type": "anti-panel", "items": items });
        let png = dispatch(&spec).expect("anti-panel");
        assert!(!png.is_empty());
        // 2 hàng: 24 + 116 + 16 + 2*62 + 10 + 16 + 34 + 18 = 358.
        assert_eq!(png_size(&png), (750, 358));
        // Đếm CHỈ trong vùng công tắc: icon tone xanh (#138fe5) và
        // footer accent (#62dcff) cũng khớp bộ lọc xanh nên đếm toàn
        // ảnh sẽ sai.
        let img = image::load_from_memory(&png).expect("decode png").to_rgba8();
        let toggles = count_toggle_blue(&img, 3);
        assert_eq!(toggles, vec![0, 0, 0], "tat ca TAT thi cong tac khong xanh");
    }

    #[test]
    fn anti_panel_hien_ghi_chu_qtv_khi_co_bot_role_notice() {
        let items: Vec<Value> = (0..3)
            .map(|i| {
                json!({
                    "label": format!("Mục {i}"),
                    "tag": "tag",
                    "icon": "ID",
                    "tone": "#138fe5",
                    "enabled": false,
                })
            })
            .collect();
        let spec = json!({
            "type": "anti-panel",
            "botRoleNotice": "⛔ BOT CHƯA CÓ QTV — Anti đang tạm ngừng xử lý. Hãy thêm bot làm phó nhóm.",
            "items": items,
        });
        let png = dispatch(&spec).expect("anti-panel");
        assert!(!png.is_empty());
        // 2 hàng + dải ghi chú 44 + khe 16: 358 + 44 + 16 = 418.
        assert_eq!(png_size(&png), (750, 418));
        // Chấm đỏ (#ff6a6a) của dải ghi chú phải có pixel trong dải
        // y = 24 + 116 + 16 .. 24 + 116 + 16 + 44 (tâm chấm x ≈ 46, y ≈ 178).
        let img = image::load_from_memory(&png).expect("decode png").to_rgba8();
        let mut red = 0usize;
        for y in 156..200 {
            for x in 36..56 {
                let p = img.get_pixel(x, y);
                if p[0] > 200 && (80..=130).contains(&p[1]) && (80..=130).contains(&p[2]) {
                    red += 1;
                }
            }
        }
        assert!(red > 20, "dai ghi chu phai co cham do, got {red}");
    }

    /// Đếm pixel xanh công-tắc-BẬT (#1f9cf0) chỉ trong vùng công tắc
    /// của từng dòng anti-panel (hình học renderer ở WIDTH=750:
    /// pad 24, cột rộng 345, khe 12; công tắc 52x28, x = cột_x + 281,
    /// y = 156 + hàng*72 + 17).
    fn count_toggle_blue(img: &image::RgbaImage, n_items: usize) -> Vec<usize> {
        let is_blue = |p: &image::Rgba<u8>| {
            let (r, g, b) = (p[0] as i32, p[1] as i32, p[2] as i32);
            b > 200 && r < 80 && (120..=190).contains(&g)
        };
        (0..n_items)
            .map(|i| {
                let col = (i % 2) as u32;
                let row = (i / 2) as u32;
                let x0 = 24 + col * 357 + 281;
                let y0 = 156 + row * 72 + 17;
                let mut n = 0usize;
                for y in y0..y0 + 28 {
                    for x in x0..x0 + 52 {
                        if is_blue(img.get_pixel(x, y)) {
                            n += 1;
                        }
                    }
                }
                n
            })
            .collect()
    }

    #[test]
    fn vip_card_renders() {
        let spec = json!({
            "type": "vip",
            "theme": "Aurora Cyber",
            "title": "VIP",
            "subtitle": "Gói VIP của bạn",
            "rows": [
                {"icon": "◆", "label": "Hạng", "lines": ["VIP 1 — Hết hạn 30/12/2026"]},
                {"icon": "♪", "label": "Nhạc", "lines": ["Không giới hạn lượt tải"]}
            ],
            "footer": "JOHNTRAN-RS"
        });
        let png = dispatch(&spec).expect("vip");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn media_card_anh_tinh_renders_750x527() {
        // Ảnh nguồn 100x80 (đỏ) lưu tạm rồi render thẻ.
        let dir = std::env::temp_dir();
        let path = dir.join("media-card-test.png");
        let img = image::RgbaImage::from_pixel(100, 80, image::Rgba([200, 40, 60, 255]));
        img.save(&path).expect("ghi png test");
        let spec = json!({
            "type": "media-card",
            "title": "Pinterest · phong cảnh",
            "subtitle": "Ảnh từ Pinterest",
            "imagePath": path.to_string_lossy(),
            "source": "Pinterest",
            "footer": "Gõ /pin <từ khóa> để tìm ảnh khác"
        });
        let png = dispatch(&spec).expect("media-card");
        assert_eq!(png_size(&png), (750, 527));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn media_card_afk_khong_anh_renders() {
        let spec = json!({
            "type": "media-card",
            "title": "Quang đã bật AFK",
            "subtitle": "Lý do: đang bận họp",
            "source": "AFK · ĐANG VẮNG MẶT",
            "footer": "AFK từ 07:00 27/11/2026"
        });
        let png = dispatch(&spec).expect("media-card afk");
        assert_eq!(png_size(&png), (750, 527));
    }

    #[test]
    fn ask_card_renders_va_dong_chieu_cao() {
        // Câu ngắn: thẻ 750 rộng, cao vừa phải (> tối thiểu 230).
        let spec = json!({
            "type": "ask-card",
            "question": "thủ đô của Pháp là gì?",
            "greeting": "🤖 Chào bạn!",
            "answer": "Paris là thủ đô của Pháp.",
            "provider": "GPT · gpt-4o-mini",
            "footer": "Gõ /ask <câu hỏi> để hỏi tiếp"
        });
        let png = dispatch(&spec).expect("ask-card");
        let (w, h) = png_size(&png);
        assert_eq!(w, 750);
        assert!(h >= 230, "thẻ quá thấp: {h}");
        // Câu dài hơn → thẻ cao hơn (chiều cao động theo dòng).
        let long_answer = "Paris là thủ đô của Pháp. ".repeat(30);
        let spec = json!({
            "type": "ask-card",
            "question": "kể về Paris",
            "greeting": "🤖 Chào bạn!",
            "answer": long_answer,
            "provider": "Gemini · gemini-3-flash",
            "footer": "Gõ /ask <câu hỏi> để hỏi tiếp"
        });
        let png2 = dispatch(&spec).expect("ask-card long");
        let (_, h2) = png_size(&png2);
        assert!(h2 > h, "câu dài phải cao hơn câu ngắn ({h2} vs {h})");
    }

    #[test]
    fn ask_card_cau_rat_dai_bi_cat_va_render_nhanh() {
        // Câu trả lời ở mức tối đa thực tế: ask_run chặn đáp án ở 6000 ký
        // tự — input 200 dòng (~8000+ ký tự, render 15,2s trong debug) là
        // ngoài thực tế. Chiều cao bị chặn ở mức tối đa 26 dòng — thẻ
        // không phình vô hạn; render phải nhanh (< 2s — chậm ở /ask là
        // gọi API AI, không phải vẽ thẻ).
        // 100 dòng x 60 ký tự (kể cả \n) = đúng 6000 ký tự, có xuống dòng
        // như đáp án AI thật — vòng wrap dừng sớm sau 26 dòng tối đa.
        let long_answer: String = "Dòng trả lời với nội dung vừa đủ dài để kiểm tra cắt ngắn.\n"
            .repeat(102)
            .chars()
            .take(6000)
            .collect();
        assert_eq!(long_answer.chars().count(), 6000);
        let spec = json!({
            "type": "ask-card",
            "question": "kể thật dài",
            "greeting": "🤖 Chào bạn!",
            "answer": long_answer,
            "provider": "GPT · gpt-4o-mini",
            "footer": "Gõ /ask <câu hỏi> để hỏi tiếp"
        });
        let start = std::time::Instant::now();
        let png = dispatch(&spec).expect("ask-card very long");
        let elapsed = start.elapsed();
        let (w, h) = png_size(&png);
        assert_eq!(w, 750);
        assert!(
            h < 1400,
            "thẻ câu cực dài phải bị chặn chiều cao, nhận {h}px"
        );
        // Ngưỡng theo build: debug render cả thẻ ngắn cũng ~5-6s (nạp font +
        // mã hoá PNG không tối ưu), nên debug cho 10s — vẫn bắt được lỗi
        // gốc (wrap hết rồi mới cắt: 15,2s với 200 dòng); release bot
        // chạy thật giữ ngưỡng 2s.
        let limit_ms = if cfg!(debug_assertions) { 10_000 } else { 2_000 };
        assert!(
            (elapsed.as_millis() as u64) < limit_ms,
            "render thẻ /ask quá chậm: {}ms (phải < {limit_ms}ms)",
            elapsed.as_millis()
        );
    }

    #[test]
    fn ask_card_khong_loi_chao_van_renders() {
        let spec = json!({
            "type": "ask-card",
            "question": "2 + 2 bằng mấy?",
            "greeting": "",
            "answer": "4.",
            "provider": "GPT · gpt-4o-mini"
        });
        let png = dispatch(&spec).expect("ask-card no greeting");
        assert_eq!(png_size(&png).0, 750);
    }


    #[test]
    fn media_card_gif_dong_giu_animation() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{AnimationDecoder, Delay, Frame as ImgFrame};
        // GIF 2 frame (đỏ → xanh, mỗi frame 120ms) làm nguồn.
        let dir = std::env::temp_dir();
        let path = dir.join("media-card-test.gif");
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut enc = GifEncoder::new(&mut buf);
            enc.set_repeat(Repeat::Infinite).unwrap();
            for color in [[255u8, 0, 0, 255], [0, 0, 255, 255]] {
                let img = image::RgbaImage::from_pixel(64, 48, image::Rgba(color));
                enc.encode_frame(ImgFrame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(120, 1),
                ))
                .unwrap();
            }
        }
        std::fs::write(&path, buf.into_inner()).expect("ghi gif test");
        let spec = json!({
            "type": "media-card",
            "title": "GIF · mèo cute",
            "subtitle": "Từ khóa: mèo cute",
            "imagePath": path.to_string_lossy(),
            "source": "Tenor",
            "footer": "Gõ /gif <từ khóa> để tìm GIF khác"
        });
        let out = render_media_gif(&spec, &path).expect("media gif");
        // GIF động: magic + decode lại được đúng 2 frame, khổ thẻ 750x527.
        assert!(out.starts_with(b"GIF89a") || out.starts_with(b"GIF87a"));
        let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(out.clone()))
            .expect("decode gif out");
        let frames = dec.into_frames().collect_frames().expect("frames out");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (750, 527));
        let (num, den) = frames[0].delay().numer_denom_ms();
        assert!((num as f64 / den.max(1) as f64 - 120.0).abs() < 15.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn generic_card_renders() {
        let spec = json!({
            "type": "card",
            "chip": "ANTI",
            "brand": "JOHNTRAN",
            "title": "Bảo vệ nhóm",
            "subtitle": "Đã bật chống spam",
            "sections": [
                {"title": "Trạng thái", "lines": ["Anti spam: BẬT", "Anti link: TẮT"]}
            ],
            "footer": "JOHNTRAN-RS"
        });
        let png = dispatch(&spec).expect("card");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn infofb_renders_profile_card() {
        // Hồi quy: /infofb từng rơi vào `unknown canvas type: infofb`
        // vì dispatch() thiếu arm "infofb" (media.rs infofb_card_spec
        // đã emit đúng type). Spec y hệt infofb_run trả về.
        let spec = json!({
            "type": "infofb",
            "name": "Mark Zuckerberg",
            "avatarUrl": "",
            "rows": [
                ["» Người theo dõi", "0"],
                ["» Lượt thích", "0"],
                ["» Giới tính", "Không công khai"],
                ["» Sinh nhật", "Không công khai"],
                ["» Địa điểm", "Không công khai"],
                ["» ID", "zuck"]
            ],
            "link": "@zuck"
        });
        let png = dispatch(&spec).expect("infofb phải render, không lỗi unknown canvas type");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn search_grid_renders_3x3() {
        let spec = json!({
            "type": "music-grid",
            "query": "Sơn Tùng",
            "page": 1,
            "totalPages": 3,
            "source": "SoundCloud",
            "prefix": "/",
            "tracks": [
                {"title": "Chạy Ngay Đi", "artist": "Sơn Tùng M-TP", "duration": "4:12", "views": "120M"},
                {"title": "Nơi Này Có Anh", "artist": "Sơn Tùng M-TP", "duration": "4:20", "views": "98M"},
                {"title": "Lạc Trôi", "artist": "Sơn Tùng M-TP", "duration": "4:00", "views": "210M"}
            ]
        });
        let png = dispatch(&spec).expect("music-grid");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn now_playing_renders() {
        let spec = json!({
            "type": "music-nowplaying",
            "title": "Chạy Ngay Đi",
            "artist": "Sơn Tùng M-TP",
            "duration": "4:12"
        });
        let png = dispatch(&spec).expect("now-playing");
        assert_eq!(png_size(&png), (750, 640));
        // Có nguồn + stats: badge SC + hàng stats vẫn cùng kích thước.
        let spec = json!({
            "type": "music-nowplaying",
            "title": "Chạy Ngay Đi",
            "artist": "Sơn Tùng M-TP",
            "duration": "4:12",
            "source": "SoundCloud",
            "plays": "1.2M lượt nghe",
            "likes": "45K thích"
        });
        let png = dispatch(&spec).expect("now-playing có stats");
        assert_eq!(png_size(&png), (750, 640));
    }

    /// now-playing với thumbnailPath: file ảnh local thật → vẽ cover
    /// (vẫn 750x640); file không tồn tại → vẽ cover fallback, không lỗi.
    #[test]
    fn now_playing_thumbnail_path_hop_le_va_loi() {
        // Dùng 1 PNG do chính renderer vẽ làm "ảnh bìa tải về".
        let cover = dispatch(&json!({
            "type": "music-nowplaying",
            "title": "Cover", "artist": "a", "duration": "0:01"
        }))
        .expect("png mẫu");
        let dir = std::env::temp_dir().join(format!(
            "canvas-thumb-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let thumb = dir.join("cover.png");
        std::fs::write(&thumb, &cover).expect("ghi ảnh mẫu");
        let spec = json!({
            "type": "music-nowplaying",
            "title": "Chạy Ngay Đi",
            "artist": "Sơn Tùng M-TP",
            "duration": "4:12",
            "thumbnailPath": thumb.to_string_lossy()
        });
        let png = dispatch(&spec).expect("now-playing có thumbnail thật");
        assert_eq!(png_size(&png), (750, 640));
        let spec_bad = json!({
            "type": "music-nowplaying",
            "title": "Chạy Ngay Đi",
            "artist": "Sơn Tùng M-TP",
            "duration": "4:12",
            "thumbnailPath": dir.join("khong-co.png").to_string_lossy()
        });
        let png = dispatch(&spec_bad).expect("now-playing thumbnail lỗi phải fallback");
        assert_eq!(png_size(&png), (750, 640));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Thẻ rank mẫu 1: 750×250, Cyan mặc định; Orange đổi accent nhưng
    /// cùng kích thước; rank 0 (chưa biết) + avatarPath hỏng vẫn vẽ
    /// (monogram fallback), không lỗi.
    #[test]
    fn rank_card_renders_750x250_ca_hai_palette() {
        for palette in ["cyan", "orange"] {
            let spec = json!({
                "type": "rank-card",
                "name": "Quang Tran",
                "level": 7,
                "xp": 120,
                "xpNeeded": 500,
                "rank": 3,
                "avatarPath": "",
                "levelUp": true,
                "palette": palette
            });
            let png = dispatch(&spec).expect("rank-card");
            assert!(!png.is_empty(), "rank-card {palette} rỗng");
            assert_eq!(png_size(&png), (750, 250), "rank-card {palette}");
        }
        // Thiếu palette → Cyan mặc định; rank 0 + avatar hỏng → fallback.
        let spec = json!({
            "type": "rank-card",
            "name": "An",
            "level": 1,
            "xp": 0,
            "xpNeeded": 100,
            "rank": 0,
            "avatarPath": "/tmp/khong-co-avatar.png",
            "levelUp": false
        });
        let png = dispatch(&spec).expect("rank-card mặc định");
        assert_eq!(png_size(&png), (750, 250));
    }

    /// Lưới /scl dạng HÀNG: 3 bài → cao 112 + 3×150 + 106 = 668.
    #[test]
    fn search_grid_rows_chieu_cao_theo_so_bai() {
        let spec = json!({
            "type": "music-grid",
            "query": "see tình",
            "source": "SoundCloud",
            "page": 1,
            "totalPages": 2,
            "tracks": [
                {"title": "Bài 1", "artist": "Ca sĩ A", "duration": "3:20", "views": "1234 lượt nghe", "likes": "56 thích"},
                {"title": "Bài 2", "artist": "Ca sĩ B", "duration": "4:00", "views": "98M"},
                {"title": "Bài 3", "artist": "Ca sĩ C", "duration": "2:30"}
            ]
        });
        let png = dispatch(&spec).expect("music-grid hàng");
        assert_eq!(png_size(&png), (750, 668));
    }

    #[test]
    fn welcome_banner_renders_750x220() {
        let spec = json!({
            "type": "welcome",
            "mode": "welcome",
            "memberName": "Quang Tran",
            "groupName": "Cộng đồng JOHNTRAN",
            "footerText": "Chúc bạn có trải nghiệm tuyệt vời",
            "botName": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("welcome");
        assert_eq!(png_size(&png), (750, 220));
    }

    #[test]
    fn welcome_status_renders_750x560() {
        let spec = json!({
            "type": "welcome",
            "mode": "status",
            "groupName": "Cộng đồng JOHNTRAN",
            "enabled": true,
            "goodbyeEnabled": true,
            "prefix": "/",
            "botName": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("welcome status");
        assert_eq!(png_size(&png), (750, 560));
    }

    #[test]
    fn theme_gallery_renders_750x967() {
        let spec = json!({
            "type": "theme",
            "current": 2
        });
        let png = dispatch(&spec).expect("theme");
        assert_eq!(png_size(&png), (750, 967));
    }

    #[test]
    fn add_word_card_renders_750x230() {
        let spec = json!({
            "type": "add-word-result",
            "word": "đồ ngu",
            "total": 12
        });
        let png = dispatch(&spec).expect("add-word-result");
        assert_eq!(png_size(&png), (750, 230));
    }

    #[test]
    fn theme_gallery_height_theo_so_nen() {
        // 0–3 nền: 1 hàng → 594px (khóa với test render trên).
        assert_eq!(theme_gallery_height(0), 594);
        assert_eq!(theme_gallery_height(1), 594);
        assert_eq!(theme_gallery_height(3), 594);
        // 4–6 nền: 2 hàng → 967px; 7–9 nền: 3 hàng → 1340px.
        assert_eq!(theme_gallery_height(4), 967);
        assert_eq!(theme_gallery_height(6), 967);
        assert_eq!(theme_gallery_height(7), 1340);
    }

    #[test]
    fn status_renders_750x525() {
        let spec = json!({
            "type": "status",
            "botName": "JOHNTRAN",
            "botAvatar": "",
            "version": "1.0.0",
            "prefix": "/",
            "uptimeSecs": 98765,
            "cpuLoad1m": 0.42,
            "ramUsed": 2147483648i64,
            "ramTotal": 8589934592i64,
            "diskUsed": 10737418240i64,
            "diskTotal": 107374182400i64,
            "netUp": "1.5 KB/s",
            "netDown": "2.0 KB/s",
            "os": "linux",
            "kernel": "6.8.0-31-generic",
            "arch": "x64",
            "threads": 120,
            "users": 3400,
            "latencyMs": 42,
            "group": {"name": "Nhóm Test", "enabled": true}
        });
        let png = dispatch(&spec).expect("status");
        assert_eq!(png_size(&png), (750, 525));
    }

    #[test]
    fn version_display_adds_v_once() {
        assert_eq!(version_display("4.0.0"), "v4.0.0");
        assert_eq!(version_display("v4.0.0"), "v4.0.0");
        assert_eq!(version_display("  4.0.0 "), "v4.0.0");
        assert_eq!(version_display(""), "v1.0.0");
    }

    #[test]
    fn stats_empty_renders_750x747() {
        let spec = json!({
            "type": "stats",
            "daily": {"day": "25/11/2026", "commands": 0, "errors": 0},
            "latency": {},
            "topCommands": [],
            "slowCommands": [],
            "slowHandlers": [],
            "caches": [],
            "uptime": "0 phút"
        });
        let png = dispatch(&spec).expect("stats");
        assert_eq!(png_size(&png), (750, 747));
    }

    #[test]
    fn stats_full_renders() {
        let spec = json!({
            "type": "stats",
            "daily": {"day": "25/11/2026", "commands": 1234, "errors": 3, "musicSearch": 40, "musicDownload": 12, "aiRequests": 5, "ttsRequests": 2},
            "latency": {"p50Ms": 120.5, "p95Ms": 480.2, "avgMs": 200.1, "lastMs": 90.0, "count": 42},
            "firstResponse": {"p95Ms": 300.0},
            "firstResponseStart": {"p95Ms": 150.0},
            "messageDeliveryAge": {"p95Ms": 800.0},
            "eventLoop": {"p95Ms": 12.0, "p99Ms": 45.0},
            "firstResponseStartByCommand": [{"command": "menu", "p95Ms": 100.0}],
            "firstResponseByCommand": [{"command": "menu", "p95Ms": 250.0}],
            "sdkPhases": [{"command": "send", "p95Ms": 180.0}],
            "listenerStages": [{"command": "parse", "p95Ms": 20.0}],
            "apiCalls": [{"command": "send", "p95Ms": 210.0}],
            "topCommands": [["menu", 300], ["scl", 120], ["status", 80]],
            "slowCommands": [{"command": "girl", "p95Ms": 900.0}],
            "slowHandlers": [{"command": "girl", "p95Ms": 850.0}],
            "caches": [{"name": "avatar", "size": 120, "max": 500, "hitRate": 0.82}],
            "uptime": "123 phút"
        });
        let png = dispatch(&spec).expect("stats full");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn jobs_empty_renders_750x750() {
        let spec = json!({
            "type": "jobs",
            "global": {"name": "global", "active": 0, "pending": 0, "concurrency": 4, "maxPending": 20},
            "lanes": [],
            "workers": [],
            "caches": [],
            "media": {"localFiles": 0, "hitRate": 0.0, "uploads": 0, "r2Configured": false},
            "memory": {"rssMb": 120.5, "heapMb": 80.2},
            "uptime": "123 phút"
        });
        let png = dispatch(&spec).expect("jobs");
        // 663 cũ + panel pipeline rỗng (1 dòng "Chưa có dữ liệu"):
        // 42 + 1*20 + 13 = 75, cộng khoảng cách 12 → 750.
        assert_eq!(png_size(&png), (750, 750));
    }

    #[test]
    fn jobs_with_pipeline_renders_taller() {
        let spec = json!({
            "type": "jobs",
            "global": {"name": "global", "active": 0, "pending": 0, "concurrency": 4, "maxPending": 20},
            "lanes": [],
            "workers": [],
            "caches": [],
            "media": {"localFiles": 0, "hitRate": 0.0, "uploads": 0, "r2Configured": false},
            "memory": {"rssMb": 120.5, "heapMb": 80.2},
            "uptime": "123 phút",
            "pipeline": [
                {"stage": "recv", "avgMs": 12.0, "p95Ms": 40.0, "lastMs": 8.0, "count": 10},
                {"stage": "total", "avgMs": 871.0, "p95Ms": 1500.0, "lastMs": 900.0, "count": 10}
            ],
            "pipelineRecent": [
                {"command": "menu", "recvMs": 12, "queueMs": 1, "routeMs": 8, "handlerMs": 210, "renderMs": 180, "uploadMs": 0, "sendMs": 640, "totalMs": 871}
            ]
        });
        let png = dispatch(&spec).expect("jobs pipeline");
        // 663 cũ + panel pipeline 3 dòng (2 chặng + 1 lệnh gần nhất):
        // 42 + 3*20 + 13 = 115, cộng khoảng cách 12 → 790.
        assert_eq!(png_size(&png), (750, 790));
    }

    #[test]
    fn jobs_with_lanes_renders() {
        let spec = json!({
            "type": "jobs",
            "global": {"name": "global", "active": 2, "pending": 1, "concurrency": 4, "maxPending": 20, "completed": 10, "failed": 1, "retried": 0, "rejected": 0, "avgWaitMs": 12.5, "avgRunMs": 300.0, "maxWaitMs": 900.0},
            "lanes": [{"name": "music", "active": 1, "pending": 0, "concurrency": 2, "maxPending": 10, "completed": 5, "failed": 0, "retried": 0, "rejected": 0, "avgWaitMs": 10.0, "avgRunMs": 200.0, "maxWaitMs": 500.0}],
            "workers": [{"name": "render", "busy": 1, "workers": 2, "pending": 0, "maxPending": 8, "failed": 0}],
            "caches": [{"name": "msg", "size": 1000, "max": 50000, "hitRate": 0.95}],
            "media": {"localFiles": 12, "hitRate": 0.5, "uploads": 3, "r2Configured": true},
            "memory": {"rssMb": 200.0, "heapMb": 150.0},
            "uptime": "60 phút"
        });
        let png = dispatch(&spec).expect("jobs lanes");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn events_status_renders_750x450() {
        let spec = json!({
            "type": "events",
            "mode": "status",
            "prefix": "/",
            "events": [
                {"key": "welcome", "label": "Chào thành viên mới", "enabled": true},
                {"key": "bye", "label": "Tạm biệt thành viên", "enabled": true},
                {"key": "rank", "label": "Xếp hạng thành viên", "enabled": false},
                {"key": "guard", "label": "Anti-Guard", "enabled": true}
            ]
        });
        let png = dispatch(&spec).expect("events status");
        assert_eq!(png_size(&png), (750, 450));
    }

    #[test]
    fn events_hosts_renders_750x256() {
        let spec = json!({
            "type": "events",
            "mode": "hosts",
            "prefix": "/",
            "hosts": ["zalo.me", "example.com"]
        });
        let png = dispatch(&spec).expect("events hosts");
        assert_eq!(png_size(&png), (750, 256));
    }

    #[test]
    fn events_hosts_empty_renders() {
        let spec = json!({"type": "events", "mode": "hosts", "prefix": "/", "hosts": []});
        let png = dispatch(&spec).expect("events hosts empty");
        assert_eq!(png_size(&png), (750, 219));
    }

    #[test]
    fn admin_renders_750x406() {
        let spec = json!({
            "type": "admin",
            "title": "DANH SÁCH QUẢN TRỊ",
            "subtitle": "Admin: 2  ·  Support: 0",
            "meta": "ADMIN DIRECTORY",
            "sections": [
                {"title": "ADMIN BOT", "items": [
                    {"name": "Quang Tran", "uid": "418669971689260834"},
                    {"name": "Admin Hai", "uid": "123456789"}
                ]},
                {"title": "SUPPORT BOT", "items": [
                    {"name": "Không có support nào", "uid": ""}
                ]}
            ],
            "footer": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("admin");
        assert_eq!(png_size(&png), (750, 406));
    }

    #[test]
    fn admin_help_renders() {
        let spec = json!({
            "type": "admin",
            "title": "QUẢN LÝ ADMIN BOT",
            "subtitle": "Lệnh quản trị và phân quyền",
            "meta": "ADMIN GUIDE",
            "sections": [
                {"title": "CÁC LỆNH", "items": [
                    {"name": "admin add [@tag/ID...]", "uid": "Thêm admin"},
                    {"name": "admin rm [@tag/ID...]", "uid": "Gỡ admin"}
                ]}
            ],
            "footer": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("admin help");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    #[test]
    fn bot_groups_renders_750x363() {
        let spec = json!({
            "type": "bot-groups",
            "botName": "JOHNTRAN",
            "botAvatar": "",
            "groups": [
                {"gid": "111", "name": "Nhóm Test 1", "avatar": "", "totalMember": 42},
                {"gid": "222", "name": "Nhóm Test 2", "avatar": "", "totalMember": 128},
                {"gid": "333", "name": "Nhóm Test 3", "avatar": "", "totalMember": 7}
            ],
            "enabledCount": 3,
            "version": "1.0.0"
        });
        let png = dispatch(&spec).expect("bot-groups");
        assert_eq!(png_size(&png), (750, 363));
    }

    #[test]
    fn bot_groups_empty_renders_750x360() {
        let spec = json!({
            "type": "bot-groups",
            "botName": "JOHNTRAN",
            "botAvatar": "",
            "groups": [],
            "enabledCount": 0,
            "version": "1.0.0"
        });
        let png = dispatch(&spec).expect("bot-groups empty");
        assert_eq!(png_size(&png), (750, 360));
    }

    #[test]
    fn topchat_renders_750x433() {
        let spec = json!({
            "type": "topchat",
            "title": "TOP CHAT HÔM NAY",
            "subtitle": "LỊCH SỬ ĐẦY ĐỦ · 25/11/2026 · 123 TIN NHẮN",
            "ranking": [
                {"uid": "1", "name": "An", "avatar": "", "count": 50},
                {"uid": "2", "name": "Bình", "avatar": "", "count": 40},
                {"uid": "3", "name": "Chi", "avatar": "", "count": 20},
                {"uid": "4", "name": "Dũng", "avatar": "", "count": 8},
                {"uid": "5", "name": "Hà", "avatar": "", "count": 5}
            ],
            "totalMessages": 123,
            "totalMembers": 5,
            "emptyMessage": ""
        });
        let png = dispatch(&spec).expect("topchat");
        assert_eq!(png_size(&png), (750, 433));
    }

    #[test]
    fn topchat_empty_renders_750x320() {
        let spec = json!({
            "type": "topchat",
            "title": "TOP CHAT HÔM NAY",
            "subtitle": "CHƯA CÓ TIN NHẮN",
            "ranking": [],
            "totalMessages": 0,
            "totalMembers": 0,
            "emptyMessage": "Nhóm chưa có tin nhắn đủ điều kiện để xếp hạng."
        });
        let png = dispatch(&spec).expect("topchat empty");
        assert_eq!(png_size(&png), (750, 320));
    }

    #[test]
    fn fmt_vi_groups_thousands() {
        assert_eq!(fmt_vi(0), "0");
        assert_eq!(fmt_vi(42), "42");
        assert_eq!(fmt_vi(1234), "1.234");
        assert_eq!(fmt_vi(1234567), "1.234.567");
    }

    #[test]
    fn mon_percent_matches_js() {
        assert_eq!(mon_percent(Some(0.82)), "82%");
        assert_eq!(mon_percent(Some(82.0)), "82%");
        assert_eq!(mon_percent(Some(0.0)), "0%");
        assert_eq!(mon_percent(None), "0%");
    }

    #[test]
    fn mon_ms_matches_js() {
        assert_eq!(mon_ms(Some(120.5)), "120.5 ms");
        assert_eq!(mon_ms(None), "N/A");
    }

    #[test]
    fn unknown_type_errors() {
        let spec = json!({"type": "nope"});
        assert!(dispatch(&spec).is_err());
    }

    #[test]
    fn format_uptime_matches_js() {
        assert_eq!(format_uptime(0), "0 giờ 0 phút");
        assert_eq!(format_uptime(3661), "1 giờ 1 phút");
        assert_eq!(format_uptime(90061), "1 ngày 1 giờ 1 phút");
    }

    #[test]
    fn initials_match_js() {
        assert_eq!(initials("Quang Tran"), "QT");
        assert_eq!(initials("An"), "A");
        assert_eq!(initials(""), "?");
    }

    // --- Game renderers (caro / sam / tlmn / noitu-guide / ghepchu) ---

    #[test]
    fn caro_empty_renders_750x972() {
        let spec = json!({
            "type": "caro",
            "session": {
                "mode": "solo",
                "status": "waiting",
                "turnSymbol": "X",
                "moves": 0,
                "board": [],
                "players": {"X": {"name": "Quang", "kind": "player"}, "O": {"name": "Bot AI", "kind": "bot"}}
            }
        });
        let png = dispatch(&spec).expect("caro empty");
        assert_eq!(png_size(&png), (750, 972));
    }

    #[test]
    fn caro_with_moves_renders() {
        let mut board: Vec<Value> = vec![Value::Null; 256];
        board[0] = json!("X");
        board[1] = json!("O");
        board[17] = json!("X");
        board[18] = json!("O");
        board[34] = json!("X");
        let spec = json!({
            "type": "caro",
            "session": {
                "mode": "pvp",
                "status": "active",
                "turnSymbol": "O",
                "moves": 5,
                "board": board,
                "players": {"X": {"name": "An", "kind": "player"}, "O": {"name": "Bình", "kind": "player"}}
            }
        });
        let png = dispatch(&spec).expect("caro moves");
        assert_eq!(png_size(&png), (750, 972));
    }

    #[test]
    fn caro_ended_renders() {
        let spec = json!({
            "type": "caro",
            "session": {
                "mode": "solo",
                "status": "ended",
                "turnSymbol": "X",
                "moves": 9,
                "winnerSymbol": "X",
                "board": [],
                "players": {"X": {"name": "Quang", "kind": "player"}, "O": {"name": "Bot AI", "kind": "bot"}}
            }
        });
        let png = dispatch(&spec).expect("caro ended");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png).0, 750);
    }

    fn sam_players() -> Value {
        json!([
            {"uid": "1", "name": "An", "handCount": 5, "place": 0},
            {"uid": "2", "name": "Bình", "handCount": 7, "place": 0},
            {"uid": "3", "name": "Chi", "handCount": 3, "place": 0},
            {"uid": "4", "name": "Dũng", "handCount": 9, "place": 0}
        ])
    }

    #[test]
    fn sam_table_renders_750x542() {
        let spec = json!({
            "type": "sam",
            "view": "table",
            "room": {
                "id": "123", "bet": 300, "mode": "normal",
                "players": sam_players(),
                "turnUid": "2", "waiting": false, "playedCount": 3,
                "lastPlay": {"name": "An", "cards": [{"suit": "b", "rank": 3}, {"suit": "r", "rank": 3}]}
            }
        });
        let png = dispatch(&spec).expect("sam table");
        assert_eq!(png_size(&png), (750, 542));
    }

    #[test]
    fn sam_table_waiting_renders() {
        let spec = json!({
            "type": "sam",
            "view": "table",
            "room": {
                "id": "123", "bet": 300, "mode": "normal",
                "players": [{"uid": "1", "name": "An", "handCount": null, "place": 0}],
                "turnUid": "", "waiting": true, "playedCount": 0,
                "lastPlay": null
            }
        });
        let png = dispatch(&spec).expect("sam waiting");
        assert_eq!(png_size(&png), (750, 542));
    }

    #[test]
    fn sam_hand_renders_750x542() {
        let spec = json!({
            "type": "sam",
            "view": "hand",
            "room": {"id": "123", "bet": 300},
            "player": {"uid": "1", "name": "An"},
            "hand": [
                {"suit": "b", "rank": 3}, {"suit": "ch", "rank": 7}, {"suit": "r", "rank": 11},
                {"suit": "c", "rank": 14}, {"suit": "b", "rank": 15}
            ],
            "isTurn": true, "isAdmin": false
        });
        let png = dispatch(&spec).expect("sam hand");
        assert_eq!(png_size(&png), (750, 542));
    }

    #[test]
    fn tlmn_table_renders_750x542() {
        let spec = json!({
            "type": "tlmn",
            "view": "table",
            "room": {
                "id": "456", "bet": 5000, "mode": "countCards", "practice": true,
                "players": sam_players(),
                "turnUid": "1", "waiting": false, "playedCount": 2,
                "lastPlay": {"name": "Bình", "type": "pairRun", "cards": [
                    {"suit": "b", "rank": 4}, {"suit": "r", "rank": 4},
                    {"suit": "b", "rank": 5}, {"suit": "r", "rank": 5}
                ]}
            }
        });
        let png = dispatch(&spec).expect("tlmn table");
        assert_eq!(png_size(&png), (750, 542));
    }

    #[test]
    fn tlmn_hand_renders_750x542() {
        let spec = json!({
            "type": "tlmn",
            "view": "hand",
            "room": {"id": "456", "bet": 5000, "mode": "ranking", "practice": false},
            "player": {"uid": "1", "name": "An"},
            "hand": [
                {"suit": "b", "rank": 3}, {"suit": "b", "rank": 4}, {"suit": "b", "rank": 5},
                {"suit": "ch", "rank": 6}, {"suit": "r", "rank": 7}, {"suit": "c", "rank": 8},
                {"suit": "b", "rank": 9}, {"suit": "b", "rank": 10}, {"suit": "b", "rank": 11},
                {"suit": "b", "rank": 12}, {"suit": "b", "rank": 13}, {"suit": "b", "rank": 14},
                {"suit": "b", "rank": 15}
            ],
            "isTurn": false, "isAdmin": true
        });
        let png = dispatch(&spec).expect("tlmn hand");
        assert_eq!(png_size(&png), (750, 542));
    }

    #[test]
    fn noitu_guide_renders_750x375() {
        let spec = json!({"type": "noitu-guide"});
        let png = dispatch(&spec).expect("noitu guide");
        assert_eq!(png_size(&png), (750, 375));
    }

    #[test]
    fn ghepchu_active_renders_750x457() {
        let spec = json!({
            "type": "ghepchu",
            "status": "active",
            "remainingSeconds": 42,
            "score": 30,
            "streak": 3,
            "bestStreak": 5,
            "correct": 3,
            "skipped": 1,
            "playerName": "Quang Tran",
            "requesterAvatarUrl": "",
            "letters": "HỌCsinH",
            "clue": "Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!",
            "version": "1.0.2",
            "botName": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("ghepchu active");
        assert_eq!(png_size(&png), (750, 457));
    }

    #[test]
    fn ghepchu_finished_renders() {
        let spec = json!({
            "type": "ghepchu",
            "status": "finished",
            "remainingSeconds": 0,
            "score": 80,
            "streak": 0,
            "bestStreak": 4,
            "correct": 8,
            "skipped": 2,
            "playerName": "An",
            "requesterAvatarUrl": "",
            "letters": "",
            "version": "1.0.2",
            "botName": "JOHNTRAN"
        });
        let png = dispatch(&spec).expect("ghepchu finished");
        assert_eq!(png_size(&png), (750, 457));
    }

    #[test]
    fn card_rank_text_matches_js() {
        assert_eq!(card_rank_text(3), "3");
        assert_eq!(card_rank_text(10), "10");
        assert_eq!(card_rank_text(11), "J");
        assert_eq!(card_rank_text(12), "Q");
        assert_eq!(card_rank_text(13), "K");
        assert_eq!(card_rank_text(14), "A");
        assert_eq!(card_rank_text(15), "2");
    }

    #[test]
    fn fmt_comma_matches_js() {
        assert_eq!(fmt_comma(0), "0");
        assert_eq!(fmt_comma(5000), "5,000");
        assert_eq!(fmt_comma(1234567), "1,234,567");
    }

    #[test]
    fn sam_combo_label_matches_js() {
        let single = vec![json!({"suit": "b", "rank": 3})];
        assert_eq!(sam_combo_label(&single), "LẺ");
        let pair = vec![json!({"suit": "b", "rank": 3}), json!({"suit": "r", "rank": 3})];
        assert_eq!(sam_combo_label(&pair), "ĐÔI");
        let straight = vec![
            json!({"suit": "b", "rank": 3}),
            json!({"suit": "b", "rank": 4}),
            json!({"suit": "b", "rank": 5}),
        ];
        assert_eq!(sam_combo_label(&straight), "SẢNH • 3 LÁ");
        let four = vec![
            json!({"suit": "b", "rank": 5}),
            json!({"suit": "r", "rank": 5}),
            json!({"suit": "c", "rank": 5}),
            json!({"suit": "ch", "rank": 5}),
        ];
        assert_eq!(sam_combo_label(&four), "TỨ QUÝ");
    }

    #[test]
    fn tlmn_combo_label_matches_js() {
        let lp = json!({"type": "pairRun", "cards": [{}, {}, {}, {}]});
        assert_eq!(tlmn_combo_label(&lp), "ĐÔI THÔNG 4 ĐÔI");
        let lp2 = json!({"type": "straight", "cards": [{}, {}, {}]});
        assert_eq!(tlmn_combo_label(&lp2), "SẢNH");
        let lp3 = json!({"type": "fourKind", "cards": [{}, {}, {}, {}]});
        assert_eq!(tlmn_combo_label(&lp3), "TỨ QUÝ");
        let lp4 = json!({"type": "single", "cards": [{}]});
        assert_eq!(tlmn_combo_label(&lp4), "LẺ");
    }

    #[test]
    fn seat_layout_matches_js() {
        assert_eq!(seat_layout(2, false).len(), 2);
        assert_eq!(seat_layout(3, false).len(), 3);
        assert_eq!(seat_layout(4, false).len(), 4);
        assert_eq!(seat_layout(4, true)[1], (22.0, 378.0, 230.0, 100.0));
        assert_eq!(seat_layout(4, false)[1], (22.0, 380.0, 230.0, 96.0));
    }

    /// Màu chữ NGẪU NHIÊN theo seed (user 2026-12-05 19:05): cùng 1
    /// spec menu render nhiều lần — header "JOHNTRAN-RS" luôn accent
    /// #62dcff bold, còn tên nhóm/phụ đổi màu trong bảng Aurora theo
    /// lần render (không còn cố định 1 màu).
    #[test]
    fn menu_render_nhieu_lan_mau_chu_random() {
        let spec = json!({
            "type": "menu",
            "requesterName": "Quang Tran",
            "botVersion": "v1.0.0",
            "prefix": "/",
            "totalCommands": 64,
            "commands": [
                {"name": "Info", "usage": "2 lệnh", "category": "Thông tin tài khoản", "slug": "info"},
                {"name": "Utility", "usage": "6 lệnh", "category": "Tiện ích dùng chung", "slug": "public"}
            ]
        });
        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        for _ in 0..6 {
            let png = dispatch(&spec).expect("menu");
            assert_eq!(png_size(&png), (750, 527));
            assert!(
                has_color_in_region(&png, "#62dcff", 70, 15, 400, 60),
                "render menu lap lai phai co header JOHNTRAN-RS accent #62dcff"
            );
            seen.insert(png);
        }
        assert!(
            seen.len() > 1,
            "6 lan render menu phai co hon 1 mau (random theo seed)"
        );
    }

    /// 2 mẫu tb của /style đều render ra PNG thật; tbStyle lạ → về
    /// mặc định 2 (Minimalist Capsule), vẫn render được.
    #[test]
    fn tb_hai_mau_render_ra_png() {
        for sid in [1u8, 2] {
            let spec = json!({
                "type": "tb",
                "tbStyle": sid,
                "text": "Bạn không có quyền dùng lệnh này.",
                "requesterName": "JOHNTRAN",
            });
            let png = dispatch(&spec).expect("tb");
            assert!(png.len() > 1000, "tb style {sid} phải render ra PNG thật");
            assert_eq!(&png[1..4], b"PNG", "tb style {sid} phải là PNG");
        }
        let spec = json!({"type": "tb", "tbStyle": 9, "text": "x"});
        assert!(dispatch(&spec).is_ok(), "tbStyle lạ phải về mặc định 2");
        // /tựhủy: tb 1 kèm recallSecs thật (60) vẫn render ra PNG
        // (footer ghi "60s" thay vì mặc định 8s).
        let spec = json!({
            "type": "tb",
            "tbStyle": 1,
            "text": "Hẹn gặp lúc 8h tối",
            "title": "TIN NHẮN TỰ HỦY · 60s",
            "requesterName": "An",
            "recallSecs": 60,
        });
        let png = dispatch(&spec).expect("tb recallSecs 60");
        assert!(png.len() > 1000, "tb recallSecs 60 phải render ra PNG thật");
        assert_eq!(&png[1..4], b"PNG", "tb recallSecs 60 phải là PNG");
    }

    /// Hồi quy: cả 6 mẫu menu đều phải đọc ảnh theme làm nền — có ảnh
    /// thì nền khác hẳn nền cứng (ảnh xuyên qua lớp phủ mờ), không có
    /// ảnh thì fallback đúng nền cứng cũ.
    #[test]
    fn menu_style_nen_doc_anh_theme() {
        // Ảnh theme giả: xanh lá đặc (0,255,0) — khác hẳn mọi nền cứng.
        let dir = std::env::temp_dir().join(format!(
            "menu-theme-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục theme test");
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([0, 255, 0]));
        img.save(dir.join("hinh-nen-gai-xinh-sexy-27.jpg"))
            .expect("ghi jpg theme test");
        std::fs::write(
            dir.join("selection.json"),
            r#"{"selected":"1","mode":"manual"}"#,
        )
        .expect("ghi selection test");
        // Guard khôi phục THEME_DIR + dọn cache khi test xong (kể cả panic).
        struct ThemeDirGuard {
            prev: Option<String>,
        }
        impl Drop for ThemeDirGuard {
            fn drop(&mut self) {
                match &self.prev {
                    Some(v) => std::env::set_var("THEME_DIR", v),
                    None => std::env::remove_var("THEME_DIR"),
                }
                invalidate_theme_photo_cache("1");
            }
        }
        let prev = std::env::var("THEME_DIR")
            .or_else(|_| std::env::var("JT_THEME_DIR"))
            .ok();
        std::env::set_var("THEME_DIR", dir.to_str().unwrap());
        let _guard = ThemeDirGuard { prev };
        invalidate_theme_photo_cache("1");
        assert!(
            active_theme_photo().is_some(),
            "ảnh theme giả phải load được"
        );

        let mean_abs_diff = |a: &Pixmap, b: &Pixmap| -> f32 {
            let mut sum = 0f64;
            let mut n = 0u64;
            for y in 0..a.height() {
                for x in 0..a.width() {
                    let pa = a.pixel(x, y).expect("pixel a");
                    let pb = b.pixel(x, y).expect("pixel b");
                    sum += (pa.red() as i32 - pb.red() as i32).unsigned_abs() as f64
                        + (pa.green() as i32 - pb.green() as i32).unsigned_abs() as f64
                        + (pa.blue() as i32 - pb.blue() as i32).unsigned_abs() as f64;
                    n += 1;
                }
            }
            (sum / (n as f64 * 3.0)) as f32
        };
        let render_bg = |sid: u8| -> Pixmap {
            let st = crate::menu_style::menu_style(sid);
            let mut pm = new_pixmap(160, 112);
            menu_paint_bg(&mut pm, &st, 160, 112);
            pm
        };
        let mut with_photo: Vec<Pixmap> = Vec::new();
        for sid in 1..=6u8 {
            with_photo.push(render_bg(sid));
        }
        // Không có ảnh: thư mục theme rỗng → fallback nền cứng.
        let empty = std::env::temp_dir().join(format!(
            "menu-theme-empty-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).expect("tạo thư mục theme rỗng");
        std::env::set_var("THEME_DIR", empty.to_str().unwrap());
        invalidate_theme_photo_cache("1");
        assert!(
            active_theme_photo().is_none(),
            "thư mục rỗng thì không có ảnh theme"
        );
        for (i, sid) in (1..=6u8).enumerate() {
            let plain = render_bg(sid);
            let diff = mean_abs_diff(&with_photo[i], &plain);
            assert!(
                diff > 15.0,
                "mẫu {sid} có ảnh theme thì nền phải khác nền cứng (diff={diff:.1})"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn tutien_menu_render_du_kho_va_co_banner_that() {
        let spec = json!({
            "type": "tutien", "kind": "menu", "title": "PHI THĂNG TIÊN GIỚI",
            "subtitle": "Bí tịch tu tiên • Lệnh /tt",
            "gameOn": true, "bossAuto": false, "daiChien": false,
            "data": { "players": 128 }, "rows": [], "lines": [],
        });
        let png = dispatch(&spec).expect("tutien menu");
        assert!(!png.is_empty());
        assert_eq!(png_size(&png), (750, 1180));
        // Dải banner 750x300 phải là ảnh thật, không phải nền trơn:
        // đếm số màu khác nhau (lấy mẫu thưa) trong vùng banner.
        let img = image::load_from_memory(&png).expect("decode png").to_rgba8();
        let mut distinct = std::collections::HashSet::new();
        for y in (0..300).step_by(7) {
            for x in (0..750).step_by(7) {
                let px = img.get_pixel(x, y);
                distinct.insert((px[0] / 16, px[1] / 16, px[2] / 16));
            }
        }
        assert!(
            distinct.len() > 40,
            "banner phai co anh that, got {} mau",
            distinct.len()
        );
    }

    #[test]
    fn tutien_hoso_linhcan_daohieu_diemdanh_hd_notice_du_kho() {
        let hoso = json!({
            "type": "tutien", "kind": "hoso",
            "data": { "name": "Wuang", "realm": "Luyện Khí", "tier": 7,
                      "exp": 1820, "exp_max": 2600, "linh_can": "Hỏa Linh Căn",
                      "dao_hieu": "Liệt Hỏa Tiên", "linh_thach": 12500,
                      "luc_chien": 8640, "vip": 0 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&hoso).expect("tutien hoso");
        assert_eq!(png_size(&png), (750, 1020));
        let linhcan = json!({
            "type": "tutien", "kind": "linhcan",
            "data": { "main": "Hỏa Linh Căn",
                      "elements": [
                        {"name": "Kim", "pct": 12}, {"name": "Mộc", "pct": 18},
                        {"name": "Thủy", "pct": 15}, {"name": "Hỏa", "pct": 42},
                        {"name": "Thổ", "pct": 13}],
                      "sinh": "Hỏa sinh Thổ", "khac": "Hỏa khắc Kim" },
            "rows": [], "lines": [],
        });
        let png = dispatch(&linhcan).expect("tutien linhcan");
        assert_eq!(png_size(&png), (750, 980));
        let daohieu = json!({
            "type": "tutien", "kind": "daohieu",
            "data": { "name": "Liệt Hỏa Tiên",
                      "meaning": "Đạo hiệu của Wuang — danh xưng đạo hữu trong tiên giới.",
                      "bonus": "Chưa có hiệu quả cộng thêm — mở ở giai đoạn sau." },
            "rows": [], "lines": [],
        });
        let png = dispatch(&daohieu).expect("tutien daohieu");
        assert_eq!(png_size(&png), (750, 820));
        let diemdanh = json!({
            "type": "tutien", "kind": "diemdanh",
            "data": { "streak": 12, "today_reward": 800,
                      "week": [true, true, true, true, true, true, false],
                      "claimed_today": true },
            "rows": [], "lines": [],
        });
        let png = dispatch(&diemdanh).expect("tutien diemdanh");
        assert_eq!(png_size(&png), (750, 920));
        // hd + notice: thẻ dòng chữ theo cùng khung design.
        let hd = json!({ "type": "tutien", "kind": "hd", "rows": [],
            "lines": ["🌱 /tt hoso — tạo hồ sơ.", "📅 /tt diemdanh — mỗi ngày +100 Linh Thạch."] });
        let png = dispatch(&hd).expect("tutien hd");
        assert_eq!(png_size(&png), (750, 1020));
        let notice = json!({ "type": "tutien", "kind": "notice", "title": "✅ ĐÃ BẬT GAME",
            "rows": [], "lines": ["Phi Thăng Tiên Giới đã mở trong nhóm này."] });
        let png = dispatch(&notice).expect("tutien notice");
        assert_eq!(png_size(&png), (750, 760));
    }

    #[test]
    fn tutien_va_van_tinhtoa_dk_du_kho_gd2() {
        // va thắng ải 12 + van quét nhanh + tinhtoa 4 giờ + dk thành công.
        let va = json!({
            "type": "tutien", "kind": "va",
            "data": { "zone": "Ải 12 — Rừng U Minh", "monster": "U Minh Lang Vương",
                      "monster_power": 7900, "reward_exp": 1200, "reward_lt": 450,
                      "win": true, "rounds": 5 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&va).expect("tutien va");
        assert_eq!(png_size(&png), (750, 960));
        let van = json!({
            "type": "tutien", "kind": "van",
            "data": { "zone": "Ải 12 — Rừng U Minh · Quét nhanh", "monster": "U Minh Lang Vương",
                      "monster_power": 7900, "reward_exp": 840, "reward_lt": 315,
                      "win": true, "rounds": 1 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&van).expect("tutien van");
        assert_eq!(png_size(&png), (750, 960));
        let tinhtoa = json!({
            "type": "tutien", "kind": "tinhtoa",
            "data": { "hours": 4, "exp_gained": 960, "rate_per_hour": 240 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&tinhtoa).expect("tutien tinhtoa");
        assert_eq!(png_size(&png), (750, 860));
        let dk = json!({
            "type": "tutien", "kind": "dk",
            "data": { "old_realm": "Luyện Khí tầng 9", "new_realm": "Trúc Cơ tầng 1",
                      "success": true, "strikes": 9 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&dk).expect("tutien dk");
        assert_eq!(png_size(&png), (750, 980));
        // dk thất bại cũng render được (thẻ báo bại).
        let dk_fail = json!({
            "type": "tutien", "kind": "dk",
            "data": { "old_realm": "Luyện Khí tầng 9", "new_realm": "Luyện Khí tầng 9",
                      "success": false, "strikes": 5 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&dk_fail).expect("tutien dk fail");
        assert_eq!(png_size(&png), (750, 980));
    }

    #[test]
    fn tutien_luyen_duc_ch_pet_pb_thap_boss_tm_du_kho_gd3() {
        // luyen thành + duc thành + ch thất bại rớt cấp (chung khung chế tạo 940).
        let luyen = json!({
            "type": "tutien", "kind": "luyen",
            "data": { "item": "Tụ Khí Đan", "from": "50 Linh Thạch", "to": "Tụ Khí Đan ×1",
                      "materials": "50 Linh Thạch · Lửa lò đan", "success_rate": 57, "success": true },
            "rows": [], "lines": [],
        });
        let png = dispatch(&luyen).expect("tutien luyen");
        assert_eq!(png_size(&png), (750, 940));
        let duc = json!({
            "type": "tutien", "kind": "duc",
            "data": { "item": "Vũ khí cấp 1", "from": "Vũ khí cấp 0", "to": "Vũ khí cấp 1",
                      "materials": "100 Linh Thạch · Lửa rèn", "success_rate": 90, "success": true },
            "rows": [], "lines": [],
        });
        let png = dispatch(&duc).expect("tutien duc");
        assert_eq!(png_size(&png), (750, 940));
        let ch_fail = json!({
            "type": "tutien", "kind": "ch",
            "data": { "item": "Trang bị cấp 2", "from": "Cấp 3", "to": "Cấp 2 (RỚT 1 CẤP)",
                      "materials": "200 Linh Thạch · Đá cường hóa", "success_rate": 64, "success": false },
            "rows": [], "lines": [],
        });
        let png = dispatch(&ch_fail).expect("tutien ch fail");
        assert_eq!(png_size(&png), (750, 940));
        // pet + pb + thap + boss + tm.
        let pet = json!({
            "type": "tutien", "kind": "pet",
            "data": { "name": "Tiểu Hỏa Hồ", "kind": "Hỏa Linh Thú", "level": 2,
                      "element": "Hỏa", "skill": "Hỏa Cầu Thuật — gây sát thương lửa lớn", "power": 30 },
            "rows": [], "lines": [],
        });
        let png = dispatch(&pet).expect("tutien pet");
        assert_eq!(png_size(&png), (750, 940));
        let pb = json!({
            "type": "tutien", "kind": "pb",
            "data": { "name": "Phụ Bản 1 — Rừng U Minh", "floor": 1, "max_floor": 20,
                      "monster": "U Minh Lang Vương", "reward": "THẮNG! +80 EXP · +50 Linh Thạch" },
            "rows": [], "lines": [],
        });
        let png = dispatch(&pb).expect("tutien pb");
        assert_eq!(png_size(&png), (750, 960));
        let thap = json!({
            "type": "tutien", "kind": "thap",
            "data": { "name": "Vạn Ma Tháp", "floor": 27, "max_floor": 100,
                      "monster": "Ma Tướng tầng 27", "reward": "THẮNG TẦNG 27! +330 EXP · +310 Linh Thạch" },
            "rows": [], "lines": [],
        });
        let png = dispatch(&thap).expect("tutien thap");
        assert_eq!(png_size(&png), (750, 960));
        let boss = json!({
            "type": "tutien", "kind": "boss",
            "data": { "name": "Cửu Vĩ Thiên Hồ", "hp_pct": 0.62,
                      "reward": "Gây 120 sát thương · +6 EXP · +12 Linh Thạch",
                      "time_left": "Boss đang hoành hành — cả nhóm cùng đánh",
                      "location": "Rừng U Minh — khu vực trung tâm" },
            "rows": [], "lines": [],
        });
        let png = dispatch(&boss).expect("tutien boss");
        assert_eq!(png_size(&png), (750, 1000));
        let tm = json!({
            "type": "tutien", "kind": "tm",
            "data": { "name": "Thanh Van Tong", "level": 1, "members": 2,
                      "max_members": 50, "contribution": 0, "leader": "Wuang" },
            "rows": [], "lines": [],
        });
        let png = dispatch(&tm).expect("tutien tm");
        assert_eq!(png_size(&png), (750, 960));
    }

    #[test]
    fn tutien_gif_asset_dokiep_giai_ma_duoc_gif89a() {
        // GIF do-kiep GĐ2 nhúng base64 phải giải mã ra GIF89a thật để
        // adapter gửi qua đường gif? được. GĐ3 KHÔNG thêm GIF luyen-dan/
        // boss (mẫu w1/w2 đã bỏ hẳn theo quyết định của user 2026-11-30).
        let b = crate::tutien_assets::do_kiep_gif_bytes()
            .expect("GIF do-kiep phai giai ma duoc");
        assert_eq!(&b[..6], b"GIF89a", "GIF do-kiep phai la GIF89a");
        assert!(b.len() > 10_000, "GIF do-kiep phai co noi dung that");
    }

    /// perf2 phương án C (a) — LRU ảnh đã decode: nạp 40 ảnh thì
    /// entries ≤ 32 (đuổi từng mục cũ nhất, không clear toàn bộ);
    /// nạp lại ảnh còn trong cache thì hit counter tăng.
    #[test]
    fn image_cache_lru_40_anh_gioi_han_32_va_hit_tang() {
        let dir = std::env::temp_dir().join(format!(
            "img-cache-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        if let Ok(mut cache) = image_cache().lock() {
            cache.clear();
        }
        for i in 0..40u32 {
            let path = dir.join(format!("img-{i:02}.png"));
            let img = image::RgbImage::from_pixel(16, 16, image::Rgb([i as u8, 100, 200]));
            img.save(&path).expect("ghi png test");
            load_local_image(path.to_str().unwrap()).expect("load ảnh test");
        }
        let (len, hits0) = image_cache()
            .lock()
            .map(|c| (c.len(), c.hits()))
            .unwrap_or((0, 0));
        assert!(len <= 32, "LRU cap 32 mục, thực tế {len}");
        assert!(len >= 32, "nạp 40 ảnh 1KB thì cache phải đầy 32 mục, thực tế {len}");
        // Ảnh mới nhất còn trong cache → hit.
        let last = dir.join("img-39.png");
        load_local_image(last.to_str().unwrap()).expect("load lại ảnh mới nhất");
        let hits1 = image_cache().lock().map(|c| c.hits()).unwrap_or(0);
        assert!(hits1 > hits0, "load lại ảnh còn cache phải tăng hit ({hits0} -> {hits1})");
        // Ảnh cũ nhất đã bị đuổi → miss (không còn trong cache).
        let first = dir.join("img-00.png");
        load_local_image(first.to_str().unwrap()).expect("load lại ảnh cũ nhất");
        let len2 = image_cache().lock().map(|c| c.len()).unwrap_or(0);
        assert!(len2 <= 32, "sau khi nạp lại ảnh cũ vẫn ≤ 32 mục, thực tế {len2}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// perf2 phương án C (b) — render /menu 2 lần: lần 2 phải hit
    /// cache nền đã vẽ; in thời gian 2 lần để đo speedup.
    #[test]
    fn menu_render_lan_2_hit_bg_cache() {
        let spec = json!({
            "type": "menu",
            "requesterName": "Quang Tran",
            "botVersion": "v1.0.0",
            "prefix": "/",
            "totalCommands": 64,
            "commands": [
                {"name": "Info", "usage": "2 lệnh", "category": "Thông tin tài khoản", "slug": "info"},
                {"name": "Utility", "usage": "6 lệnh", "category": "Tiện ích dùng chung", "slug": "public"},
                {"name": "Music", "usage": "2 lệnh", "category": "Nghe nhạc trực tuyến", "slug": "music"},
                {"name": "Game", "usage": "4 lệnh", "category": "Trò chơi giải trí", "slug": "game"},
                {"name": "Tools", "usage": "4 lệnh", "category": "Tự động hóa tác vụ", "slug": "tools"},
                {"name": "Anti", "usage": "24 lệnh", "category": "Bảo vệ nhóm", "slug": "anti"},
                {"name": "Group", "usage": "3 lệnh", "category": "Quản lý thành viên", "slug": "manager"},
                {"name": "Admin", "usage": "9 lệnh", "category": "Quản trị bot", "slug": "admin"},
                {"name": "Bot", "usage": "6 lệnh", "category": "Theo dõi bot", "slug": "mybot"},
                {"name": "Special", "usage": "4 lệnh", "category": "Lệnh đặc biệt", "slug": "hidden"}
            ]
        });
        bg_base_cache_clear();
        let t1 = std::time::Instant::now();
        let png1 = dispatch(&spec).expect("menu lần 1");
        let d1 = t1.elapsed();
        let (h0, m0, _) = bg_base_cache_stats();
        let t2 = std::time::Instant::now();
        let png2 = dispatch(&spec).expect("menu lần 2");
        let d2 = t2.elapsed();
        let (h1, m1, _) = bg_base_cache_stats();
        eprintln!("[perf2-test] /menu lần 1 {d1:?} lần 2 {d2:?} hits {h0}->{h1} misses {m0}->{m1}");
        assert_eq!(png_size(&png1), (750, 527));
        assert_eq!(png_size(&png2), (750, 527));
        assert!(m0 >= 1, "lần 1 phải miss bg-base ít nhất 1 (thực tế {m0})");
        assert!(h1 > h0, "lần 2 phải hit bg-base cache ({h0} -> {h1})");
    }

    /// perf3 — dispatch JPEG trực tiếp từ Pixmap phải ra JPEG hợp lệ
    /// và byte-identical với đường PNG -> decode -> JPEG cũ (PNG
    /// lossless nên RGB đầu vào JPEG y hệt nhau). Ghim để refactor
    /// sau không làm lệch output đã gửi cho user.
    #[test]
    fn dispatch_jpeg_truc_tiep_byte_identical_voi_duong_png_cu() {
        let is_jpeg = |b: &[u8]| b.len() > 1000 && b[0] == 0xFF && b[1] == 0xD8;
        // mybank: dispatch_jpeg q88 == png_bytes_to_jpeg(PNG, 88).
        let spec_mb = json!({"type": "mybank", "template": 1});
        let direct = dispatch_jpeg(&spec_mb).expect("mybank jpeg");
        assert!(is_jpeg(&direct), "mybank phai ra JPEG");
        let png = crate::mybank::render_mybank_card_template(1).expect("mybank png");
        assert_eq!(direct, png_bytes_to_jpeg(png, 88).expect("mybank via png"));
        // get-qr / style-picker: chỉ assert JPEG hợp lệ + kích thước
        // (KHÔNG assert byte-identical như mybank — 2 thẻ này random
        // màu chữ theo `render_seed()` thời gian nên 2 lần render liên
        // tiếp đã khác nhau; tính byte-identical của JPEG trực tiếp so
        // với đường PNG cũ đã verify trên cùng 1 pixmap ở bench perf3).
        let spec_qr = json!({"type": "get-qr", "content": "https://zalo.me/0123456789"});
        let direct = dispatch_jpeg(&spec_qr).expect("getqr jpeg");
        assert!(is_jpeg(&direct), "getqr phai ra JPEG");
        assert_eq!(png_size(&direct), (750, 527));
        let spec_pk = json!({"type": "style-picker", "menuStyle": 3, "tbStyle": 1});
        let direct = dispatch_jpeg(&spec_pk).expect("picker jpeg");
        assert!(is_jpeg(&direct), "picker phai ra JPEG");
        // Picker cao 1566 (7 mẫu menu = 3 hàng tile) thay vì 1216 (6 mẫu).
        assert_eq!(png_size(&direct), (1280, 1566));
        // tutien: JPEG hợp lệ, kích thước 750x1180 (menu).
        let spec_tt = json!({
            "type": "tutien", "kind": "menu", "title": "PHI THĂNG TIÊN GIỚI",
            "gameOn": true, "bossAuto": false, "daiChien": false,
            "data": {"players": 12}
        });
        let direct = dispatch_jpeg(&spec_tt).expect("tutien jpeg");
        assert!(is_jpeg(&direct), "tutien phai ra JPEG");
        assert_eq!(png_size(&direct), (750, 1180));
    }
}

