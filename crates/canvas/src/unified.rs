//! Renderer ĐỒNG BỘ — 1 mẫu duy nhất cho toàn bộ card (xem
//! `~/workspace/card-mau/dong-bo/TEMPLATE.md`).
//!
//! Shell + helpers chuẩn TEMPLATE §1/§4/§5/§6/§7 (khung 2 lớp, header,
//! footer, pill, thanh tiến độ, hàng stats, lưới) + `render_unified`
//! vẽ trọn 1 card từ spec mẫu (`family` + `body`). Các hàm render thật
//! (`render.rs`, `tutien.rs`, ...) vẽ body của chúng bên trong cùng
//! shell này thông qua các primitive chung (`theme::paint_aurora_background`
//! `theme::panel_aurora`, token `menu_style::FLAT_*` — nay đều phẳng
//! theo TEMPLATE); module này là bản tham chiếu sống của shell đó.
//! Vẽ bằng đúng primitive thật của crate canvas (`crate::theme` +
//! token `menu_style::FLAT_*` + font nhúng JetBrains Mono), không PIL,
//! không ảnh AI. Avatar/thumb trong mẫu là monogram/placeholder phẳng
//! (nội dung thật lấy path local khi port).

use crate::menu_style::{
    flat_hairline, FLAT_ACCENT, FLAT_BG, FLAT_GOLD, FLAT_GREEN, FLAT_INK, FLAT_INK2, FLAT_MUTE,
    FLAT_SURFACE, FLAT_SURFACE2,
};
use crate::theme::{
    circle_path, draw_text, draw_text_max, encode_png, fill_path, fill_rect, fill_round_rect,
    measure_text, new_pixmap, random_text_colors, render_seed, stroke_path, stroke_round_rect,
    wrap_text_lines, Fonts, RandomTextColors, Rgba,
};
use serde_json::Value;
use std::cell::Cell;
use tiny_skia::Pixmap;

// --- Kích thước khung (TEMPLATE §1/§4/§7) -------------------------------
const W: f32 = 750.0;
const PANEL: f32 = 16.0; // inset khung trong
const CX0: f32 = 40.0; // lề trái nội dung (16 + 24)
const CX1: f32 = 710.0; // lề phải nội dung
const CW: f32 = 670.0; // rộng nội dung
const BODY_TOP: f32 = 116.0; // body bắt đầu (sau header + divider)
const FOOT_EXTRA: f32 = 120.0; // BODY_TOP + body_h + FOOT_EXTRA = cao card
const NOFOOT_EXTRA: f32 = 32.0; // card không footer (tb)

// --- Màu ---------------------------------------------------------------
// Bộ 3 màu chữ của lần render unified hiện tại — NGẪU NHIÊN theo seed
// (user 2026-12-05 19:05: màu random phải thấy được trên card).
// Đặt ở đầu `render_unified`; `ink()`/`ink2()` đọc từ đây. Mặc định
// (không qua `render_unified`, vd test gọi helper trực tiếp) là bộ
// cố định TEMPLATE §2. `accent()` KHÔNG random — luôn #62dcff thương
// hiệu (thanh tiến độ, pill, ring, badge giữ nguyên).
thread_local! {
    static TEXT_COLORS: Cell<Option<RandomTextColors>> = const { Cell::new(None) };
}

fn ink() -> Rgba {
    TEXT_COLORS.with(|c| {
        c.get()
            .map(|tc| tc.primary)
            .unwrap_or_else(|| Rgba::from_hex(FLAT_INK, 1.0))
    })
}
fn ink2() -> Rgba {
    TEXT_COLORS.with(|c| {
        c.get()
            .map(|tc| tc.secondary)
            .unwrap_or_else(|| Rgba::from_hex(FLAT_INK2, 1.0))
    })
}
fn mute() -> Rgba {
    Rgba::from_hex(FLAT_MUTE, 1.0)
}
fn accent() -> Rgba {
    Rgba::from_hex(FLAT_ACCENT, 1.0)
}
fn gold() -> Rgba {
    Rgba::from_hex(FLAT_GOLD, 1.0)
}
fn green() -> Rgba {
    Rgba::from_hex(FLAT_GREEN, 1.0)
}
fn red() -> Rgba {
    Rgba::from_hex("#ff6b6b", 1.0)
}
fn surf2() -> Rgba {
    Rgba::from_hex(FLAT_SURFACE2, 1.0)
}
fn surf() -> Rgba {
    Rgba::from_hex(FLAT_SURFACE, 1.0)
}

/// Màu theo tên trong spec: ink | ink2 | mute | accent | gold | green | red.
fn col(name: &str) -> Rgba {
    match name {
        "green" => green(),
        "gold" => gold(),
        "red" => red(),
        "accent" => accent(),
        "mute" => mute(),
        "ink2" => ink2(),
        _ => ink(),
    }
}

// --- Đọc spec ----------------------------------------------------------
fn gs<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}
fn gi(v: &Value, k: &str, d: i64) -> i64 {
    v.get(k).and_then(|x| x.as_i64()).unwrap_or(d)
}
fn gf(v: &Value, k: &str, d: f64) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(d)
}
fn gb(v: &Value, k: &str, d: bool) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(d)
}
fn ga<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}
fn spaced(s: &str) -> String {
    s.chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

// --- Primitive chữ (y = baseline) --------------------------------------
fn t(pm: &mut Pixmap, f: &Fonts, text: &str, x: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Bold" } else { "JT" },
        text,
        x,
        y,
        size,
        c,
        "left",
    );
}
fn tm(pm: &mut Pixmap, f: &Fonts, text: &str, x: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        c,
        "left",
    );
}
fn tc(pm: &mut Pixmap, f: &Fonts, text: &str, cx: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Bold" } else { "JT" },
        text,
        cx,
        y,
        size,
        c,
        "center",
    );
}
fn tcm(pm: &mut Pixmap, f: &Fonts, text: &str, cx: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        cx,
        y,
        size,
        c,
        "center",
    );
}
fn tr(pm: &mut Pixmap, f: &Fonts, text: &str, rx: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Bold" } else { "JT" },
        text,
        rx,
        y,
        size,
        c,
        "right",
    );
}
fn trm(pm: &mut Pixmap, f: &Fonts, text: &str, rx: f32, y: f32, size: f32, bold: bool, c: Rgba) {
    draw_text(
        pm,
        f,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        rx,
        y,
        size,
        c,
        "right",
    );
}
fn tmax(
    pm: &mut Pixmap,
    f: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    size: f32,
    bold: bool,
    c: Rgba,
) {
    draw_text_max(
        pm,
        f,
        if bold { "JT-Bold" } else { "JT" },
        text,
        x,
        y,
        size,
        c,
        "left",
        Some(max_w),
    );
}
/// Mono + cắt "…" khi quá rộng.
fn tmmax(
    pm: &mut Pixmap,
    f: &Fonts,
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    size: f32,
    bold: bool,
    c: Rgba,
) {
    draw_text_max(
        pm,
        f,
        if bold { "JT-Mono-Bold" } else { "JT-Mono" },
        text,
        x,
        y,
        size,
        c,
        "left",
        Some(max_w),
    );
}

// --- Primitive hình ----------------------------------------------------
fn circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba) {
    if let Some(p) = circle_path(cx, cy, r) {
        fill_path(pm, &p, c);
    }
}
fn ring(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba, w: f32) {
    if let Some(p) = circle_path(cx, cy, r) {
        stroke_path(pm, &p, c, w);
    }
}
fn hline(pm: &mut Pixmap, x1: f32, x2: f32, y: f32) {
    fill_rect(pm, x1, y, (x2 - x1).max(0.0), 1.0, flat_hairline());
}
fn panel(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32) {
    fill_round_rect(pm, x, y, w, h, r, surf());
    stroke_round_rect(pm, x, y, w, h, r, flat_hairline(), 1.0);
}
fn panel2(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32) {
    fill_round_rect(pm, x, y, w, h, r, surf2());
    stroke_round_rect(pm, x, y, w, h, r, flat_hairline(), 1.0);
}

/// Avatar/monogram phẳng: tròn SURFACE2 + viền accent + initial trắng.
fn avatar(pm: &mut Pixmap, f: &Fonts, cx: f32, cy: f32, d: f32, name: &str) {
    circle(pm, cx, cy, d / 2.0, surf2());
    ring(pm, cx, cy, d / 2.0 - 0.75, accent(), 1.5);
    let ch = name.chars().next().unwrap_or('?').to_string().to_uppercase();
    let size = d * 0.42;
    tc(pm, f, &ch, cx, cy + size * 0.36, size, true, ink());
}

/// Pill outline (bo 999, h=28): trả x trái. Neo phải tại `right_x`.
fn pill(pm: &mut Pixmap, f: &Fonts, right_x: f32, y: f32, text: &str, fg: Rgba, bd: Rgba) -> f32 {
    let w = measure_text(f, "JT-Mono-Bold", text, 10.5) + 28.0;
    let x = right_x - w;
    stroke_round_rect(pm, x, y, w, 28.0, 14.0, bd, 1.0);
    tcm(pm, f, text, x + w / 2.0, y + 19.0, 10.5, true, fg);
    x
}
/// Pill fill đặc, chữ tối.
fn pill_fill(pm: &mut Pixmap, f: &Fonts, right_x: f32, y: f32, text: &str, bg: Rgba) -> f32 {
    let w = measure_text(f, "JT-Mono-Bold", text, 10.5) + 28.0;
    let x = right_x - w;
    fill_round_rect(pm, x, y, w, 28.0, 14.0, bg);
    tcm(
        pm,
        f,
        text,
        x + w / 2.0,
        y + 19.0,
        10.5,
        true,
        Rgba::from_hex("#0a0f1a", 1.0),
    );
    x
}
/// Pill trạng thái OK / WARN / FAIL / OFF.
fn status_pill(pm: &mut Pixmap, f: &Fonts, right_x: f32, y: f32, status: &str) -> f32 {
    let (label, c) = match status {
        "ok" | "OK" | "SỐNG" => ("OK", green()),
        "warn" | "WARN" | "CẢNH BÁO" => ("WARN", gold()),
        "fail" | "FAIL" | "LỖI" => ("FAIL", red()),
        "off" | "OFF" | "TẮT" => ("OFF", mute()),
        other => (other, mute()),
    };
    pill(pm, f, right_x, y, label, c, c.a(0.7))
}

/// Thanh tiến độ: track SURFACE2 bo 999 h=10, fill accent.
fn bar(pm: &mut Pixmap, x: f32, y: f32, w: f32, frac: f32, fill: Rgba) {
    fill_round_rect(pm, x, y, w, 10.0, 5.0, surf2());
    let fw = (w * frac.clamp(0.0, 1.0)).max(if frac > 0.0 { 10.0 } else { 0.0 });
    if fw > 0.0 {
        fill_round_rect(pm, x, y, fw, 10.0, 5.0, fill);
    }
}
/// Thanh phân đoạn kiểu rank: 20 segment, gap 4.
fn seg_bar(pm: &mut Pixmap, x: f32, y: f32, w: f32, frac: f32, fill: Rgba) {
    let n = 20usize;
    let gap = 4.0;
    let sw = (w - gap * (n as f32 - 1.0)) / n as f32;
    let filled = (frac.clamp(0.0, 1.0) * n as f32).round() as usize;
    for i in 0..n {
        let sx = x + i as f32 * (sw + gap);
        fill_round_rect(
            pm,
            sx,
            y,
            sw,
            10.0,
            5.0,
            if i < filled { fill } else { surf2() },
        );
    }
}

/// Label mono 10.5 bold MUTE, uppercase (trả baseline y).
fn lbl(pm: &mut Pixmap, f: &Fonts, text: &str, x: f32, y: f32) {
    tm(pm, f, &text.to_uppercase(), x, y, 10.5, true, mute());
}

/// Tiêu đề section H2 13 bold trái + meta mono 11 accent phải. `y` = top.
fn section_head(pm: &mut Pixmap, f: &Fonts, x: f32, y: f32, w: f32, title: &str, meta: &str) {
    t(pm, f, title, x, y + 11.0, 13.0, true, ink());
    if !meta.is_empty() {
        trm(pm, f, meta, x + w, y + 11.0, 11.0, false, accent());
    }
}

/// Tiêu đề H1 26 bold + meta phải. `y` = top. Cao khối = 34.
fn h1(pm: &mut Pixmap, f: &Fonts, x: f32, y: f32, w: f32, title: &str, meta: &str) {
    tmax(pm, f, title, x, y + 24.0, w - 120.0, 26.0, true, ink());
    if !meta.is_empty() {
        trm(pm, f, meta, x + w, y + 22.0, 11.0, false, accent());
    }
}

/// Hàng stats: label mono trên + giá trị bold dưới (tự thu nhỏ nếu dài).
fn stat_cell(pm: &mut Pixmap, f: &Fonts, x: f32, y: f32, w: f32, label: &str, value: &str, c: Rgba) {
    lbl(pm, f, label, x, y + 10.0);
    let mut size = 30.0;
    let mw = measure_text(f, "JT-Bold", value, size);
    if mw > w - 16.0 {
        size = (size * (w - 16.0) / mw).max(18.0);
    }
    t(pm, f, value, x, y + 44.0, size, true, c);
}

// --- Khung + header + footer -------------------------------------------
fn shell(h: u32) -> (Pixmap, Fonts) {
    let fonts = Fonts::load();
    let mut pm = new_pixmap(750, h);
    fill_rect(
        &mut pm,
        0.0,
        0.0,
        W,
        h as f32,
        Rgba::from_hex(FLAT_BG, 1.0),
    );
    stroke_round_rect(
        &mut pm,
        5.0,
        5.0,
        W - 10.0,
        h as f32 - 10.0,
        16.0,
        flat_hairline(),
        1.0,
    );
    fill_round_rect(
        &mut pm,
        PANEL,
        PANEL,
        W - 2.0 * PANEL,
        h as f32 - 2.0 * PANEL,
        16.0,
        surf(),
    );
    stroke_round_rect(
        &mut pm,
        PANEL,
        PANEL,
        W - 2.0 * PANEL,
        h as f32 - 2.0 * PANEL,
        16.0,
        flat_hairline(),
        1.0,
    );
    (pm, fonts)
}

fn header(pm: &mut Pixmap, f: &Fonts, spec: &Value) {
    let name = gs(spec, "name");
    let name = if name.is_empty() { "Người dùng" } else { name };
    avatar(pm, f, 62.0, 62.0, 44.0, name);
    tmax(pm, f, name, 96.0, 60.0, 460.0, 22.0, true, ink());
    // "JOHNTRAN" nhấn mạnh: accent #62dcff bold, 13px (user 2026-12-05 19:05).
    tm(pm, f, &spaced("JOHNTRAN"), 96.0, 80.0, 13.0, true, accent());
    let chip = gs(spec, "chip");
    if !chip.is_empty() {
        pill(pm, f, CX1, 48.0, chip, accent(), accent().a(0.6));
    }
    hline(pm, CX0, CX1, 100.0);
}

fn footer(pm: &mut Pixmap, f: &Fonts, h: f32, spec: &Value) {
    hline(pm, CX0, CX1, h - 60.0);
    tm(pm, f, "JOHNTRAN-RS", CX0, h - 34.0, 10.5, true, mute());
    let meta = gs(spec, "footer");
    if !meta.is_empty() {
        trm(pm, f, meta, CX1, h - 34.0, 10.5, false, mute());
    }
}

// --- menu ----------------------------------------------------------------
fn menu_height(spec: &Value) -> f32 {
    let n = ga(spec, "groups").len().max(1);
    let rows = (n + 1) / 2;
    24.0 + 16.0 + rows as f32 * 76.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn menu_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let total = gi(spec, "total", 77);
    let groups = ga(spec, "groups");
    tm(
        pm,
        f,
        &format!("{} DANH MỤC · {} LỆNH KHẢ DỤNG", groups.len(), total),
        CX0,
        y + 12.0,
        12.0,
        false,
        mute(),
    );
    pill_fill(pm, f, CX1, y, "FLAT · STYLE 7", accent());
    let mut yy = y + 40.0;
    let tile_w = (CW - 12.0) / 2.0;
    for (i, g) in groups.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let x = CX0 + col * (tile_w + 12.0);
        let ty = yy + row * (76.0 + 12.0);
        panel2(pm, x, ty, tile_w, 76.0, 12.0);
        circle(pm, x + 38.0, ty + 38.0, 18.0, surf());
        ring(pm, x + 38.0, ty + 38.0, 18.0, accent().a(0.6), 1.0);
        tc(
            pm,
            f,
            gs(g, "icon"),
            x + 38.0,
            ty + 46.0,
            16.0,
            true,
            accent(),
        );
        tmax(
            pm,
            f,
            gs(g, "name"),
            x + 64.0,
            ty + 32.0,
            tile_w - 80.0,
            15.0,
            true,
            ink(),
        );
        tm(
            pm,
            f,
            &format!("{} LỆNH", gi(g, "count", 0)),
            x + 64.0,
            ty + 54.0,
            11.0,
            false,
            mute(),
        );
    }
    let rows = (groups.len().max(1) + 1) / 2;
    yy + rows as f32 * 76.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- scl search ----------------------------------------------------------
fn scl_search_height(spec: &Value) -> f32 {
    let n = ga(spec, "tracks").len().max(1);
    34.0 + 16.0 + n as f32 * 108.0 + (n.saturating_sub(1)) as f32 * 12.0 + 20.0 + 34.0
}
fn scl_search_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(
        pm,
        f,
        CX0,
        y,
        CW,
        &format!("KẾT QUẢ: {}", gs(spec, "query")),
        gs(spec, "page"),
    );
    let mut yy = y + 50.0;
    for (i, trk) in ga(spec, "tracks").iter().enumerate() {
        panel2(pm, CX0, yy, CW, 108.0, 12.0);
        // Badge hạng 1/2/3: GREEN / GOLD / ACCENT đặc; 4+: chữ mono.
        let rank = i + 1;
        if rank <= 3 {
            let bg = if rank == 1 {
                green()
            } else if rank == 2 {
                gold()
            } else {
                accent()
            };
            fill_round_rect(pm, CX0 + 12.0, yy + 37.0, 34.0, 34.0, 8.0, bg);
            tcm(
                pm,
                f,
                &rank.to_string(),
                CX0 + 29.0,
                yy + 60.0,
                16.0,
                true,
                Rgba::from_hex("#0a0f1a", 1.0),
            );
        } else {
            tm(
                pm,
                f,
                &rank.to_string(),
                CX0 + 22.0,
                yy + 60.0,
                16.0,
                true,
                mute(),
            );
        }
        // Thumb tròn phẳng + nốt nhạc.
        circle(pm, CX0 + 108.0, yy + 54.0, 40.0, surf());
        ring(pm, CX0 + 108.0, yy + 54.0, 40.0, flat_hairline(), 1.0);
        tc(pm, f, "♪", CX0 + 108.0, yy + 64.0, 26.0, false, accent());
        tmax(
            pm,
            f,
            gs(trk, "title"),
            CX0 + 164.0,
            yy + 38.0,
            CW - 180.0,
            18.0,
            true,
            ink(),
        );
        tmax(
            pm,
            f,
            gs(trk, "artist"),
            CX0 + 164.0,
            yy + 64.0,
            CW - 180.0,
            15.0,
            false,
            accent(),
        );
        tm(
            pm,
            f,
            gs(trk, "meta"),
            CX0 + 164.0,
            yy + 90.0,
            12.0,
            false,
            mute(),
        );
        yy += 120.0;
    }
    yy -= 12.0;
    // Pager: PREV / OUT / NEXT (NEXT là nút chính).
    let mut px = CX0 + (CW - (3.0 * 96.0 + 2.0 * 12.0)) / 2.0;
    for (label, main) in [("◀ PREV", false), ("✕ OUT", false), ("NEXT ▶", true)] {
        let w = 96.0;
        if main {
            fill_round_rect(pm, px, yy + 20.0, w, 34.0, 17.0, accent());
            tcm(
                pm,
                f,
                label,
                px + w / 2.0,
                yy + 42.0,
                11.0,
                true,
                Rgba::from_hex("#0a0f1a", 1.0),
            );
        } else {
            stroke_round_rect(pm, px, yy + 20.0, w, 34.0, 17.0, flat_hairline(), 1.0);
            tcm(pm, f, label, px + w / 2.0, yy + 42.0, 11.0, true, ink2());
        }
        px += w + 12.0;
    }
    yy + 54.0
}

// --- scl media / now-playing ---------------------------------------------
fn scl_media_height(_spec: &Value) -> f32 {
    180.0 + 16.0 + 18.0 + 2.0 * 48.0 + 8.0
}
fn scl_media_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    // Thumb vuông bo 12.
    fill_round_rect(pm, CX0, y, 180.0, 180.0, 12.0, surf2());
    stroke_round_rect(pm, CX0, y, 180.0, 180.0, 12.0, flat_hairline(), 1.0);
    tc(pm, f, "♪", CX0 + 90.0, y + 112.0, 52.0, false, accent());
    let x = CX0 + 204.0;
    let w = CW - 204.0;
    lbl(pm, f, "ĐANG PHÁT", x, y + 12.0);
    tmax(pm, f, gs(spec, "title"), x, y + 48.0, w, 22.0, true, ink());
    tmax(pm, f, gs(spec, "artist"), x, y + 78.0, w, 16.0, false, accent());
    tm(pm, f, gs(spec, "album"), x, y + 102.0, 12.0, false, mute());
    bar(pm, x, y + 124.0, w, gf(spec, "frac", 0.45) as f32, accent());
    tm(
        pm,
        f,
        gs(spec, "pos"),
        x,
        y + 152.0,
        11.0,
        false,
        mute(),
    );
    trm(pm, f, gs(spec, "dur"), x + w, y + 152.0, 11.0, false, mute());
    let mut yy = y + 196.0;
    lbl(pm, f, "TIẾP THEO", CX0, yy + 10.0);
    yy += 18.0;
    let queue = ga(spec, "queue");
    for (qi, q) in queue.iter().take(2).enumerate() {
        circle(pm, CX0 + 18.0, yy + 24.0, 18.0, surf2());
        tc(pm, f, "♪", CX0 + 18.0, yy + 30.0, 14.0, false, accent());
        tmax(pm, f, gs(q, "title"), CX0 + 48.0, yy + 22.0, 420.0, 15.0, true, ink());
        tmax(
            pm,
            f,
            gs(q, "artist"),
            CX0 + 48.0,
            yy + 42.0,
            420.0,
            12.0,
            false,
            mute(),
        );
        trm(pm, f, gs(q, "dur"), CX1, yy + 30.0, 12.0, false, mute());
        yy += 48.0;
        if qi == 0 && queue.len() > 1 {
            hline(pm, CX0, CX1, yy);
        }
    }
    yy + 8.0
}

// --- stk bảng mục ---------------------------------------------------------
fn stk_bang_height(spec: &Value) -> f32 {
    let n = ga(spec, "cats").len().max(1);
    let rows = (n + 2) / 3;
    34.0 + 16.0 + rows as f32 * 86.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn stk_bang_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(pm, f, CX0, y, CW, gs(spec, "title"), gs(spec, "meta"));
    let mut yy = y + 50.0;
    let tile_w = (CW - 24.0) / 3.0;
    for (i, c) in ga(spec, "cats").iter().enumerate() {
        let col = (i % 3) as f32;
        let row = (i / 3) as f32;
        let x = CX0 + col * (tile_w + 12.0);
        let ty = yy + row * (86.0 + 12.0);
        panel2(pm, x, ty, tile_w, 86.0, 12.0);
        tmax(
            pm,
            f,
            gs(c, "name"),
            x + 16.0,
            ty + 32.0,
            tile_w - 32.0,
            15.0,
            true,
            ink(),
        );
        tm(
            pm,
            f,
            &format!("{} KHUNG", gi(c, "count", 0)),
            x + 16.0,
            ty + 58.0,
            11.0,
            false,
            mute(),
        );
        // Vạch accent nhỏ dưới tên mục.
        fill_round_rect(pm, x + 16.0, ty + 68.0, 28.0, 3.0, 1.5, accent());
    }
    let rows = (ga(spec, "cats").len().max(1) + 2) / 3;
    yy + rows as f32 * 86.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- stk dis (lưới khung 1 mục) -------------------------------------------
fn stk_dis_height(spec: &Value) -> f32 {
    let n = ga(spec, "frames").len().max(1);
    let rows = (n + 4) / 5;
    34.0 + 16.0 + rows as f32 * 150.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn stk_dis_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(pm, f, CX0, y, CW, gs(spec, "title"), gs(spec, "meta"));
    let mut yy = y + 50.0;
    let cell_w = (CW - 32.0) / 5.0;
    for (i, fr) in ga(spec, "frames").iter().enumerate() {
        let col = (i % 5) as f32;
        let row = (i / 5) as f32;
        let x = CX0 + col * (cell_w + 8.0);
        let ty = yy + row * (150.0 + 12.0);
        // Khung mẫu: nền SURFACE2 bo 10 + id mono + tên dưới.
        fill_round_rect(pm, x, ty, cell_w, 112.0, 10.0, surf2());
        stroke_round_rect(pm, x, ty, cell_w, 112.0, 10.0, flat_hairline(), 1.0);
        tcm(
            pm,
            f,
            &format!("#{}", gi(fr, "id", 0)),
            x + cell_w / 2.0,
            ty + 62.0,
            13.0,
            true,
            accent(),
        );
        tm(
            pm,
            f,
            gs(fr, "name"),
            x + 2.0,
            ty + 136.0,
            10.5,
            false,
            ink2(),
        );
    }
    let rows = (ga(spec, "frames").len().max(1) + 4) / 5;
    yy + rows as f32 * 150.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- stk top / tt bxh / topchat (hàng xếp hạng chung) ---------------------
fn rank_rows_height(n: usize) -> f32 {
    34.0 + 16.0 + n.max(1) as f32 * 56.0 + (n.saturating_sub(1)) as f32 * 8.0
}
fn rank_rows_draw(
    pm: &mut Pixmap,
    f: &Fonts,
    spec: &Value,
    y: f32,
    title: &str,
    meta: &str,
    key_sub: &str,
    key_val: &str,
) -> f32 {
    h1(pm, f, CX0, y, CW, title, meta);
    let mut yy = y + 50.0;
    let rows = ga(spec, "rows");
    for (i, r) in rows.iter().enumerate() {
        let rank = i + 1;
        if rank <= 3 {
            let bg = if rank == 1 {
                green()
            } else if rank == 2 {
                gold()
            } else {
                accent()
            };
            fill_round_rect(pm, CX0, yy + 11.0, 34.0, 34.0, 8.0, bg);
            tcm(
                pm,
                f,
                &rank.to_string(),
                CX0 + 17.0,
                yy + 34.0,
                16.0,
                true,
                Rgba::from_hex("#0a0f1a", 1.0),
            );
        } else {
            tm(pm, f, &rank.to_string(), CX0 + 8.0, yy + 34.0, 16.0, true, mute());
        }
        avatar(pm, f, CX0 + 74.0, yy + 28.0, 36.0, gs(r, "name"));
        tmax(pm, f, gs(r, "name"), CX0 + 102.0, yy + 26.0, 380.0, 15.0, true, ink());
        tm(
            pm,
            f,
            gs(r, key_sub),
            CX0 + 102.0,
            yy + 46.0,
            11.0,
            false,
            mute(),
        );
        trm(
            pm,
            f,
            gs(r, key_val),
            CX1,
            yy + 34.0,
            13.0,
            true,
            accent(),
        );
        yy += 56.0;
        if i + 1 < rows.len() {
            hline(pm, CX0, CX1, yy - 4.0);
            yy += 8.0;
        }
    }
    yy
}

// --- tt hoso ---------------------------------------------------------------
fn tt_hoso_height(spec: &Value) -> f32 {
    let n = ga(spec, "rows").len().max(1);
    84.0 + 20.0 + 56.0 + 16.0 + 34.0 + 16.0 + n as f32 * 40.0
}
fn tt_hoso_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let p = spec.get("player").cloned().unwrap_or(Value::Null);
    avatar(pm, f, CX0 + 32.0, y + 42.0, 64.0, gs(&p, "name"));
    tmax(pm, f, gs(&p, "name"), CX0 + 80.0, y + 30.0, 400.0, 24.0, true, ink());
    t(pm, f, gs(&p, "dao_hieu"), CX0 + 80.0, y + 56.0, 14.0, false, accent());
    pill_fill(
        pm,
        f,
        CX1,
        y + 8.0,
        &format!("VIP {}", gi(&p, "vip", 0)),
        gold(),
    );
    trm(
        pm,
        f,
        &format!("LỰC CHIẾN {}", gs(&p, "luc_chien")),
        CX1,
        y + 62.0,
        12.0,
        true,
        gold(),
    );
    let mut yy = y + 104.0;
    // Strip 4 stats.
    let stats = [
        ("CẢNH GIỚI", gs(&p, "canh_gioi"), "accent"),
        ("LINH THẠCH", gs(&p, "linh_thach"), "ink"),
        ("TU VI", gs(&p, "tu_vi"), "ink"),
        ("TUỔI THỌ", gs(&p, "tuoi_tho"), "ink"),
    ];
    let cw4 = CW / 4.0;
    for (i, (lb, v, c)) in stats.iter().enumerate() {
        stat_cell(pm, f, CX0 + i as f32 * cw4, yy, cw4, lb, v, col(c));
    }
    yy += 56.0 + 16.0;
    // Thanh EXP.
    bar(pm, CX0, yy, CW, gf(&p, "pct", 0.65) as f32 / 100.0, accent());
    tm(
        pm,
        f,
        &format!("EXP {}/{}", gs(&p, "exp"), gs(&p, "exp_max")),
        CX0,
        yy + 28.0,
        11.0,
        false,
        mute(),
    );
    trm(
        pm,
        f,
        &format!("{}%", gf(&p, "pct", 65.0) as i64),
        CX1,
        yy + 28.0,
        11.0,
        false,
        mute(),
    );
    yy += 34.0 + 16.0;
    for r in ga(spec, "rows") {
        tm(pm, f, gs(&r, "k"), CX0, yy + 14.0, 12.0, false, mute());
        trm(pm, f, gs(&r, "v"), CX1, yy + 14.0, 12.0, true, ink2());
        yy += 40.0;
        hline(pm, CX0, CX1, yy - 8.0);
    }
    yy - 8.0
}

// --- tt pk -----------------------------------------------------------------
fn tt_pk_height(_spec: &Value) -> f32 {
    180.0 + 20.0 + 44.0
}
fn tt_pk_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let card_w = (CW - 60.0) / 2.0;
    for (i, key) in ["p1", "p2"].iter().enumerate() {
        let p = spec.get(*key).cloned().unwrap_or(Value::Null);
        let x = CX0 + i as f32 * (card_w + 60.0);
        panel2(pm, x, y, card_w, 180.0, 12.0);
        avatar(pm, f, x + card_w / 2.0, y + 52.0, 56.0, gs(&p, "name"));
        tcm(pm, f, gs(&p, "name"), x + card_w / 2.0, y + 108.0, 16.0, true, ink());
        tcm(
            pm,
            f,
            &format!("LỰC CHIẾN {}", gs(&p, "luc_chien")),
            x + card_w / 2.0,
            y + 132.0,
            12.0,
            true,
            gold(),
        );
        let hp = gf(&p, "hp", 0.6) as f32;
        bar(pm, x + 20.0, y + 148.0, card_w - 40.0, hp, if i == 0 { accent() } else { red() });
    }
    // Vòng VS giữa.
    circle(pm, CX0 + CW / 2.0, y + 90.0, 30.0, surf2());
    ring(pm, CX0 + CW / 2.0, y + 90.0, 30.0, gold(), 1.5);
    tc(
        pm,
        f,
        "VS",
        CX0 + CW / 2.0,
        y + 98.0,
        18.0,
        true,
        gold(),
    );
    let mut yy = y + 200.0;
    let win = gs(spec, "winner");
    pill_fill(pm, f, CX0 + CW / 2.0 + 90.0, yy, &format!("{} THẮNG", win.to_uppercase()), green());
    tm(
        pm,
        f,
        gs(spec, "result"),
        CX0 + CW / 2.0 + 100.0,
        yy + 19.0,
        12.0,
        false,
        mute(),
    );
    yy + 44.0
}

// --- rank ------------------------------------------------------------------
fn rank_height(_spec: &Value) -> f32 {
    130.0 + 16.0 + 10.0 + 12.0 + 20.0
}
fn rank_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let name = gs(spec, "name");
    avatar(pm, f, CX0 + 55.0, y + 65.0, 110.0, name);
    let tx = CX0 + 130.0;
    lbl(pm, f, if gb(spec, "level_up", false) { "LEVEL UP!" } else { "RANK" }, tx, y + 22.0);
    tmax(pm, f, name, tx, y + 56.0, 300.0, 26.0, true, accent());
    // LVL + RANK lớn bên phải.
    let rx = CX1;
    lbl(pm, f, "LVL", rx - 190.0, y + 22.0);
    t(pm, f, &gi(spec, "level", 12).to_string(), rx - 190.0, y + 66.0, 44.0, true, accent());
    lbl(pm, f, "RANK", rx - 90.0, y + 22.0);
    t(
        pm,
        f,
        &format!("#{}", gi(spec, "rank", 3)),
        rx - 90.0,
        y + 66.0,
        44.0,
        true,
        accent(),
    );
    let mut yy = y + 146.0;
    seg_bar(pm, CX0, yy, CW, gf(spec, "pct", 65.0) as f32 / 100.0, accent());
    yy += 22.0;
    tm(
        pm,
        f,
        &format!("EXP {}/{}", gs(spec, "exp"), gs(spec, "exp_max")),
        CX0,
        yy + 8.0,
        11.0,
        false,
        mute(),
    );
    trm(
        pm,
        f,
        &format!("{}%", gf(spec, "pct", 65.0) as i64),
        CX1,
        yy + 8.0,
        11.0,
        false,
        mute(),
    );
    yy + 20.0
}

// --- mybank (bản 750 — live giữ khổ 1080×2160) ----------------------------
fn mybank_height(_spec: &Value) -> f32 {
    240.0
}
fn mybank_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    // QR thật (crate qrcode) trên nền trắng bo 12.
    let content = gs(spec, "qr");
    let content = if content.is_empty() {
        "BIDV|19034567890123|TRẦN ĐÌNH QUANG"
    } else {
        content
    };
    fill_round_rect(pm, CX0, y, 220.0, 220.0, 12.0, Rgba::from_hex("#ffffff", 1.0));
    if let Ok(code) = crate::getqr::make_qr(content) {
        let n = code.width();
        let total = n + 8;
        let cell = 200.0 / total as f32;
        let black = Rgba::from_hex("#000000", 1.0);
        for my in 0..n {
            for mx in 0..n {
                if code[(mx, my)] == qrcode::Color::Dark {
                    fill_rect(
                        pm,
                        CX0 + 10.0 + (mx + 4) as f32 * cell,
                        y + 10.0 + (my + 4) as f32 * cell,
                        cell + 0.6,
                        cell + 0.6,
                        black,
                    );
                }
            }
        }
    }
    let x = CX0 + 244.0;
    let w = CW - 244.0;
    lbl(pm, f, "NGÂN HÀNG", x, y + 12.0);
    tmax(pm, f, gs(spec, "bank"), x, y + 44.0, w, 20.0, true, ink());
    let rows = [
        ("SỐ TÀI KHOẢN", gs(spec, "account")),
        ("CHỦ TÀI KHOẢN", gs(spec, "holder")),
        ("NỘI DUNG", gs(spec, "content")),
    ];
    let mut yy = y + 76.0;
    for (k, v) in rows {
        lbl(pm, f, k, x, yy + 10.0);
        tm(pm, f, v, x, yy + 34.0, 13.0, true, ink2());
        yy += 52.0;
    }
    y + 240.0
}

// --- checkapi ---------------------------------------------------------------
fn checkapi_height(spec: &Value) -> f32 {
    let mut h = 56.0 + 16.0;
    for g in ga(spec, "groups") {
        let n = ga(&g, "rows").len().max(1);
        h += 28.0 + 8.0 + 12.0 + n as f32 * 56.0 + 12.0 + 16.0;
    }
    h - 16.0
}
fn checkapi_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    // Strip 6 số.
    let stats = ga(spec, "stats");
    let cw6 = CW / 6.0;
    for (i, s) in stats.iter().enumerate() {
        stat_cell(
            pm,
            f,
            CX0 + i as f32 * cw6,
            y,
            cw6,
            gs(s, "label"),
            gs(s, "value"),
            col(gs(s, "color")),
        );
    }
    let mut yy = y + 72.0;
    for g in ga(spec, "groups") {
        section_head(pm, f, CX0, yy, CW, gs(&g, "name"), gs(&g, "meta"));
        yy += 28.0 + 8.0;
        let rows = ga(&g, "rows");
        let ph = 12.0 + rows.len() as f32 * 56.0 + 12.0;
        panel2(pm, CX0, yy, CW, ph, 12.0);
        let mut ry = yy + 12.0;
        for (i, r) in rows.iter().enumerate() {
            tmax(pm, f, gs(r, "name"), CX0 + 16.0, ry + 22.0, 360.0, 15.0, true, ink());
            tm(pm, f, gs(r, "sub"), CX0 + 16.0, ry + 44.0, 11.0, false, mute());
            let pill_x = status_pill(pm, f, CX1 - 16.0, ry + 14.0, gs(r, "status"));
            trm(pm, f, gs(r, "ms"), pill_x - 12.0, ry + 32.0, 12.0, false, ink2());
            ry += 56.0;
            if i + 1 < rows.len() {
                hline(pm, CX0 + 16.0, CX1 - 16.0, ry - 4.0);
            }
        }
        yy += ph + 16.0;
    }
    yy - 16.0
}

// --- info / profile ---------------------------------------------------------
fn info_height(spec: &Value) -> f32 {
    84.0 + 16.0 + ga(spec, "rows").len().max(1) as f32 * 44.0
}
fn info_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    avatar(pm, f, CX0 + 32.0, y + 42.0, 64.0, gs(spec, "name"));
    tmax(pm, f, gs(spec, "name"), CX0 + 80.0, y + 30.0, 420.0, 24.0, true, ink());
    tm(pm, f, gs(spec, "sub"), CX0 + 80.0, y + 56.0, 12.0, false, accent());
    let mut yy = y + 100.0;
    let rows = ga(spec, "rows");
    for (i, r) in rows.iter().enumerate() {
        tm(pm, f, gs(r, "k"), CX0, yy + 16.0, 12.0, false, mute());
        trm(pm, f, gs(r, "v"), CX1, yy + 16.0, 12.0, true, ink2());
        yy += 44.0;
        if i + 1 < rows.len() {
            hline(pm, CX0, CX1, yy - 8.0);
        }
    }
    yy - 8.0
}

// --- tb / thông báo ----------------------------------------------------------
fn tb_height(_spec: &Value) -> f32 {
    90.0
}
fn tb_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    circle(pm, CX0 + 22.0, y + 24.0, 22.0, surf2());
    ring(pm, CX0 + 22.0, y + 24.0, 22.0, gold(), 1.5);
    tc(pm, f, "!", CX0 + 22.0, y + 32.0, 20.0, true, gold());
    tmax(pm, f, gs(spec, "title"), CX0 + 58.0, y + 22.0, 480.0, 18.0, true, ink());
    let lines = wrap_text_lines(f, "JT", 15.0, gs(spec, "body"), CW - 58.0);
    let mut yy = y + 48.0;
    for ln in lines.iter().take(2) {
        t(pm, f, ln, CX0 + 58.0, yy, 15.0, false, ink2());
        yy += 22.0;
    }
    trm(pm, f, gs(spec, "meta"), CX1, y + 22.0, 11.0, true, accent());
    y + 90.0
}

// --- ask ---------------------------------------------------------------------
fn ask_height(spec: &Value, f: &Fonts) -> f32 {
    let q = wrap_text_lines(f, "JT", 17.0, gs(spec, "question"), CW).len();
    let a = wrap_text_lines(f, "JT", 15.0, gs(spec, "answer"), CW).len();
    24.0 + (q.max(1) as f32) * 26.0 + 16.0 + 24.0 + (a.max(1) as f32) * 22.0
}
fn ask_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    lbl(pm, f, "CÂU HỎI", CX0, y + 10.0);
    let q = wrap_text_lines(f, "JT", 17.0, gs(spec, "question"), CW);
    let mut yy = y + 24.0;
    for ln in &q {
        t(pm, f, ln, CX0, yy + 18.0, 17.0, true, ink());
        yy += 26.0;
    }
    yy += 16.0;
    hline(pm, CX0, CX1, yy - 8.0);
    lbl(pm, f, "TRẢ LỜI", CX0, yy + 10.0);
    let a = wrap_text_lines(f, "JT", 15.0, gs(spec, "answer"), CW);
    yy += 24.0;
    for ln in &a {
        t(pm, f, ln, CX0, yy + 16.0, 15.0, false, ink2());
        yy += 22.0;
    }
    yy
}

// --- welcome ------------------------------------------------------------------
fn welcome_height(spec: &Value) -> f32 {
    84.0 + 16.0 + ga(spec, "rules").len().max(1) as f32 * 36.0
}
fn welcome_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    avatar(pm, f, CX0 + 32.0, y + 42.0, 64.0, gs(spec, "name"));
    tmax(pm, f, gs(spec, "title"), CX0 + 80.0, y + 30.0, 480.0, 24.0, true, ink());
    tmax(
        pm,
        f,
        gs(spec, "sub"),
        CX0 + 80.0,
        y + 56.0,
        480.0,
        14.0,
        false,
        accent(),
    );
    let mut yy = y + 100.0;
    for (i, r) in ga(spec, "rules").iter().enumerate() {
        tm(
            pm,
            f,
            &format!("{:02}", i + 1),
            CX0,
            yy + 14.0,
            12.0,
            true,
            accent(),
        );
        tmax(pm, f, gs(r, "text"), CX0 + 36.0, yy + 14.0, CW - 36.0, 14.0, false, ink2());
        yy += 36.0;
    }
    yy
}

// --- anti panel ---------------------------------------------------------------
fn anti_height(spec: &Value) -> f32 {
    let n = ga(spec, "items").len().max(1);
    let rows = (n + 1) / 2;
    34.0 + 16.0 + rows as f32 * 64.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn anti_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(pm, f, CX0, y, CW, gs(spec, "title"), gs(spec, "meta"));
    let mut yy = y + 50.0;
    let tile_w = (CW - 12.0) / 2.0;
    for (i, it) in ga(spec, "items").iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let x = CX0 + col * (tile_w + 12.0);
        let ty = yy + row * (64.0 + 12.0);
        panel2(pm, x, ty, tile_w, 64.0, 12.0);
        tmax(
            pm,
            f,
            gs(it, "name"),
            x + 16.0,
            ty + 28.0,
            tile_w - 100.0,
            15.0,
            true,
            ink(),
        );
        tm(
            pm,
            f,
            gs(it, "desc"),
            x + 16.0,
            ty + 50.0,
            11.0,
            false,
            mute(),
        );
        // Toggle: ON = fill GREEN chữ tối, OFF = SURFACE2 chữ MUTE.
        let on = gb(it, "on", false);
        let tw = 58.0;
        let tx = x + tile_w - 16.0 - tw;
        if on {
            fill_round_rect(pm, tx, ty + 18.0, tw, 28.0, 14.0, green());
            tcm(
                pm,
                f,
                "BẬT",
                tx + tw / 2.0,
                ty + 37.0,
                10.5,
                true,
                Rgba::from_hex("#0a0f1a", 1.0),
            );
        } else {
            fill_round_rect(pm, tx, ty + 18.0, tw, 28.0, 14.0, surf2());
            stroke_round_rect(pm, tx, ty + 18.0, tw, 28.0, 14.0, flat_hairline(), 1.0);
            tcm(pm, f, "TẮT", tx + tw / 2.0, ty + 37.0, 10.5, true, mute());
        }
    }
    let rows = (ga(spec, "items").len().max(1) + 1) / 2;
    yy + rows as f32 * 64.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- status / stats / jobs -----------------------------------------------------
fn status_height(spec: &Value) -> f32 {
    let n = ga(spec, "metrics").len().max(1);
    56.0 + 16.0 + n as f32 * 52.0 + (n.saturating_sub(1)) as f32 * 8.0
}
fn status_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let stats = ga(spec, "stats");
    let n = stats.len().max(1);
    let cw = CW / n as f32;
    for (i, s) in stats.iter().enumerate() {
        stat_cell(
            pm,
            f,
            CX0 + i as f32 * cw,
            y,
            cw,
            gs(s, "label"),
            gs(s, "value"),
            col(gs(s, "color")),
        );
    }
    let mut yy = y + 72.0;
    for (i, m) in ga(spec, "metrics").iter().enumerate() {
        tm(pm, f, gs(m, "label"), CX0, yy + 14.0, 12.0, false, mute());
        trm(pm, f, gs(m, "value"), CX1, yy + 14.0, 12.0, true, ink2());
        bar(pm, CX0, yy + 26.0, CW, gf(m, "pct", 0.5) as f32, accent());
        yy += 52.0;
        if i + 1 < ga(spec, "metrics").len() {
            yy += 8.0;
        }
    }
    yy
}

// --- theme gallery ---------------------------------------------------------------
fn theme_height(_spec: &Value) -> f32 {
    34.0 + 16.0 + 120.0 + 12.0 + 20.0
}
fn theme_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(pm, f, CX0, y, CW, gs(spec, "title"), gs(spec, "meta"));
    let mut yy = y + 50.0;
    let tile_w = (CW - 24.0) / 3.0;
    for (i, th) in ga(spec, "themes").iter().enumerate().take(3) {
        let x = CX0 + i as f32 * (tile_w + 12.0);
        fill_round_rect(pm, x, yy, tile_w, 120.0, 12.0, surf2());
        stroke_round_rect(pm, x, yy, tile_w, 120.0, 12.0, flat_hairline(), 1.0);
        // "Ảnh" mẫu: vạch accent + tên mẫu ở giữa (placeholder phẳng).
        fill_round_rect(pm, x + 16.0, yy + 48.0, 40.0, 4.0, 2.0, accent());
        tmax(
            pm,
            f,
            gs(th, "name"),
            x + 16.0,
            yy + 82.0,
            tile_w - 32.0,
            14.0,
            true,
            ink(),
        );
        if gb(th, "active", false) {
            pill_fill(pm, f, x + tile_w - 12.0, yy + 12.0, "ĐANG DÙNG", green());
        }
    }
    yy += 120.0 + 12.0;
    tm(
        pm,
        f,
        "ẢNH NỀN THEME — MẪU PLACEHOLDER PHẲNG, ẢNH THẬT KHI PORT",
        CX0,
        yy + 12.0,
        10.5,
        false,
        mute(),
    );
    yy + 20.0
}

// --- vip ---------------------------------------------------------------------
fn vip_height(spec: &Value) -> f32 {
    let n = ga(spec, "rows").len().max(1);
    34.0 + 16.0 + n as f32 * 56.0 + (n.saturating_sub(1)) as f32 * 8.0
}
fn vip_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    h1(pm, f, CX0, y, CW, gs(spec, "title"), gs(spec, "meta"));
    let mut yy = y + 50.0;
    for (i, r) in ga(spec, "rows").iter().enumerate() {
        circle(pm, CX0 + 16.0, yy + 28.0, 14.0, surf2());
        ring(pm, CX0 + 16.0, yy + 28.0, 14.0, green(), 1.5);
        tc(pm, f, "✓", CX0 + 16.0, yy + 33.0, 13.0, true, green());
        tmax(pm, f, gs(r, "name"), CX0 + 44.0, yy + 26.0, 480.0, 15.0, true, ink());
        tm(pm, f, gs(r, "desc"), CX0 + 44.0, yy + 46.0, 11.0, false, mute());
        yy += 56.0;
        if i + 1 < ga(spec, "rows").len() {
            hline(pm, CX0, CX1, yy - 4.0);
            yy += 8.0;
        }
    }
    yy
}

// --- caro --------------------------------------------------------------------
fn caro_height(_spec: &Value) -> f32 {
    480.0 + 16.0 + 56.0
}
fn caro_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    use tiny_skia::PathBuilder;
    let bx = CX0 + (CW - 480.0) / 2.0;
    fill_round_rect(pm, bx, y, 480.0, 480.0, 12.0, surf2());
    stroke_round_rect(pm, bx, y, 480.0, 480.0, 12.0, flat_hairline(), 1.0);
    let step = 480.0 / 14.0;
    let grid_c = Rgba(255, 255, 255, 0.12);
    // Đường lưới 1px PHẢI ở tọa độ nguyên: tiny-skia 0.11 (debug) panic
    // khi fill_rect rộng 1px ở x lẻ (width về 0 sau làm tròn fixed-point).
    for i in 0..15 {
        let p = (bx + i as f32 * step).round();
        fill_rect(pm, p, y, 1.0, 480.0, grid_c);
        let q = (y + i as f32 * step).round();
        fill_rect(pm, bx, q, 480.0, 1.0, grid_c);
    }
    // Vài nước mẫu từ spec.
    for m in ga(spec, "moves") {
        let r = gi(m, "r", 0) as f32;
        let c = gi(m, "c", 0) as f32;
        let cx = bx + c * step;
        let cy = y + r * step;
        if gs(m, "m") == "X" {
            let mut pb = PathBuilder::new();
            let d = 9.0;
            pb.move_to(cx - d, cy - d);
            pb.line_to(cx + d, cy + d);
            pb.move_to(cx + d, cy - d);
            pb.line_to(cx - d, cy + d);
            if let Some(p) = pb.finish() {
                stroke_path(pm, &p, accent(), 3.0);
            }
        } else {
            ring(pm, cx, cy, 10.0, gold(), 3.0);
        }
    }
    let mut yy = y + 496.0;
    let players = ga(spec, "players");
    for (i, p) in players.iter().enumerate().take(2) {
        let x = CX0 + i as f32 * (CW / 2.0);
        avatar(pm, f, x + 18.0, yy + 28.0, 36.0, gs(p, "name"));
        tmax(pm, f, gs(p, "name"), x + 46.0, yy + 26.0, 220.0, 15.0, true, ink());
        tm(
            pm,
            f,
            &format!("QUÂN {} · {}", gs(p, "mark"), gs(p, "sub")),
            x + 46.0,
            yy + 46.0,
            11.0,
            false,
            mute(),
        );
    }
    if gs(spec, "turn") == "p1" {
        pill_fill(pm, f, CX1, yy + 14.0, "LƯỢT BẠN", accent());
    }
    yy + 56.0
}

// --- sam / tlmn ----------------------------------------------------------------
fn sam_height(_spec: &Value) -> f32 {
    240.0 + 16.0 + 120.0
}
fn sam_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    // Bàn: panel2 + pot giữa + 4 ghế.
    panel2(pm, CX0, y, CW, 240.0, 12.0);
    tcm(pm, f, "POT", CX0 + CW / 2.0, y + 96.0, 10.5, true, mute());
    tcm(
        pm,
        f,
        gs(spec, "pot"),
        CX0 + CW / 2.0,
        y + 128.0,
        22.0,
        true,
        gold(),
    );
    let seats = [
        (CX0 + 90.0, y + 60.0),
        (CX1 - 90.0, y + 60.0),
        (CX0 + 90.0, y + 180.0),
        (CX1 - 90.0, y + 180.0),
    ];
    for (i, p) in ga(spec, "players").iter().enumerate().take(4) {
        let (sx, sy) = seats[i];
        avatar(pm, f, sx, sy, 40.0, gs(p, "name"));
        tcm(pm, f, gs(p, "name"), sx, sy + 44.0, 12.0, true, ink());
        tcm(
            pm,
            f,
            &format!("{} LÁ", gi(p, "cards", 0)),
            sx,
            sy + 62.0,
            10.5,
            false,
            mute(),
        );
        if gb(p, "turn", false) {
            ring(pm, sx, sy, 22.0, accent(), 2.0);
        }
    }
    // Tay bài: 5 lá trắng.
    let mut yy = y + 256.0;
    lbl(pm, f, "BÀI CỦA BẠN", CX0, yy + 10.0);
    yy += 24.0;
    let card_w = 64.0;
    let card_h = 88.0;
    let total_w = 5.0 * card_w + 4.0 * 10.0;
    let mut cx = CX0 + (CW - total_w) / 2.0;
    for c in ga(spec, "hand").iter().take(5) {
        let suit = gs(c, "suit");
        let red_suit = suit == "♥" || suit == "♦";
        let cc = if red_suit {
            Rgba::from_hex("#e5484d", 1.0)
        } else {
            Rgba::from_hex("#1a2433", 1.0)
        };
        fill_round_rect(pm, cx, yy, card_w, card_h, 8.0, Rgba::from_hex("#ffffff", 1.0));
        stroke_round_rect(pm, cx, yy, card_w, card_h, 8.0, flat_hairline(), 1.0);
        t(pm, f, gs(c, "rank"), cx + 8.0, yy + 24.0, 18.0, true, cc);
        t(pm, f, suit, cx + 8.0, yy + 48.0, 18.0, true, cc);
        cx += card_w + 10.0;
    }
    yy + card_h + 8.0
}

// --- menu biến thể (user chọn 2026-12-04 12:28) -------------------------
// Dữ liệu thật từ registry (router menu_groups): 10 nhóm, tổng 77 lệnh
// hiển thị (78 registry trừ "menu"); checkapi thuộc Tools (5→6).
// A = list dọc có mô tả · B = tile 3 cột + mô tả · C1/C2 = 2 trang.

/// Dòng strip chung: "N DANH MỤC · M LỆNH KHẢ DỤNG" + pill phải.
fn menu_var_strip(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32, pill_text: &str) {
    let groups = ga(spec, "groups");
    let total = gi(spec, "total", 77);
    tm(
        pm,
        f,
        &format!("{} DANH MỤC · {} LỆNH KHẢ DỤNG", groups.len(), total),
        CX0,
        y + 12.0,
        12.0,
        false,
        mute(),
    );
    pill_fill(pm, f, CX1, y, pill_text, accent());
}

/// Vòng icon phẳng: tròn SURFACE + viền accent + ký tự accent.
fn group_icon(pm: &mut Pixmap, f: &Fonts, cx: f32, cy: f32, r: f32, icon: &str, size: f32) {
    circle(pm, cx, cy, r, surf());
    ring(pm, cx, cy, r, accent().a(0.6), 1.0);
    tc(pm, f, icon, cx, cy + size * 0.5, size, true, accent());
}

// --- A: list dọc có mô tả ---------------------------------------------
fn menu_var_a_height(spec: &Value) -> f32 {
    40.0 + ga(spec, "groups").len().max(1) as f32 * 64.0
}
fn menu_var_a_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    menu_var_strip(pm, f, spec, y, "LIST DỌC");
    let yy = y + 40.0;
    let n = ga(spec, "groups").len();
    for (i, g) in ga(spec, "groups").iter().enumerate() {
        let row = yy + i as f32 * 64.0;
        group_icon(pm, f, CX0 + 32.0, row + 32.0, 18.0, gs(g, "icon"), 16.0);
        tmax(
            pm,
            f,
            gs(g, "name"),
            CX0 + 64.0,
            row + 30.0,
            400.0,
            15.0,
            true,
            ink(),
        );
        tmmax(
            pm,
            f,
            gs(g, "desc"),
            CX0 + 64.0,
            row + 52.0,
            440.0,
            11.0,
            false,
            mute(),
        );
        pill(
            pm,
            f,
            CX1,
            row + 18.0,
            &format!("{} LỆNH", gi(g, "count", 0)),
            accent(),
            accent().a(0.6),
        );
        if i + 1 < n {
            hline(pm, CX0, CX1, row + 64.0);
        }
    }
    yy + n as f32 * 64.0
}

// --- B: tile 3 cột + mô tả ----------------------------------------------
// Tên 13px (14px cắt "…" 5/10 tên), mô tả wrap 2 dòng (không cắt "…").
fn menu_var_b_height(spec: &Value) -> f32 {
    let n = ga(spec, "groups").len().max(1);
    let rows = (n + 2) / 3;
    40.0 + rows as f32 * 112.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn menu_var_b_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    menu_var_strip(pm, f, spec, y, "TILE + MÔ TẢ");
    let yy = y + 40.0;
    let tile_w = (CW - 24.0) / 3.0;
    let n = ga(spec, "groups").len();
    for (i, g) in ga(spec, "groups").iter().enumerate() {
        let col = (i % 3) as f32;
        let row = (i / 3) as f32;
        let x = CX0 + col * (tile_w + 12.0);
        let ty = yy + row * (112.0 + 12.0);
        panel2(pm, x, ty, tile_w, 112.0, 12.0);
        group_icon(pm, f, x + 28.0, ty + 28.0, 16.0, gs(g, "icon"), 15.0);
        tmax(
            pm,
            f,
            gs(g, "name"),
            x + 52.0,
            ty + 33.0,
            tile_w - 64.0,
            12.0,
            true,
            ink(),
        );
        let lines = wrap_text_lines(f, "JT-Mono", 11.0, gs(g, "desc"), tile_w - 32.0);
        for (li, ln) in lines.iter().take(2).enumerate() {
            tm(pm, f, ln, x + 16.0, ty + 62.0 + li as f32 * 18.0, 11.0, false, mute());
        }
        tm(
            pm,
            f,
            &format!("{} LỆNH", gi(g, "count", 0)),
            x + 16.0,
            ty + 100.0,
            11.0,
            false,
            accent(),
        );
    }
    let rows = (n.max(1) + 2) / 3;
    yy + rows as f32 * 112.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- C1: trang 1 — 10 nhóm, tile lớn + trạng thái ------------------------
// Menu chỉ render khi bot đang BẬT trong nhóm (cổng OFF chặn trước),
// nên mọi nhóm đều BẬT ở trạng thái mẫu này.
fn menu_var_c1_height(spec: &Value) -> f32 {
    let n = ga(spec, "groups").len().max(1);
    let rows = (n + 1) / 2;
    40.0 + rows as f32 * 84.0 + (rows.saturating_sub(1)) as f32 * 12.0
}
fn menu_var_c1_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    menu_var_strip(pm, f, spec, y, "TRANG 1/2");
    let yy = y + 40.0;
    let tile_w = (CW - 12.0) / 2.0;
    let n = ga(spec, "groups").len();
    for (i, g) in ga(spec, "groups").iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let x = CX0 + col * (tile_w + 12.0);
        let ty = yy + row * (84.0 + 12.0);
        panel2(pm, x, ty, tile_w, 84.0, 12.0);
        group_icon(pm, f, x + 38.0, ty + 42.0, 18.0, gs(g, "icon"), 16.0);
        // Tên được tối đa tới mép trái pill BẬT (trừ 12px), không cắt cứng 160px.
        let pill_w = measure_text(f, "JT-Mono-Bold", "BẬT", 10.5) + 28.0;
        let name_max = (tile_w - 16.0 - pill_w) - 64.0 - 12.0;
        tmax(
            pm,
            f,
            gs(g, "name"),
            x + 64.0,
            ty + 36.0,
            name_max,
            14.0,
            true,
            ink(),
        );
        tm(
            pm,
            f,
            &format!("{} LỆNH", gi(g, "count", 0)),
            x + 64.0,
            ty + 60.0,
            11.0,
            false,
            mute(),
        );
        pill_fill(pm, f, x + tile_w - 16.0, ty + 28.0, "BẬT", green());
    }
    let rows = (n.max(1) + 1) / 2;
    yy + rows as f32 * 84.0 + (rows.saturating_sub(1)) as f32 * 12.0
}

// --- C2: trang 2 — chi tiết 1 nhóm (Game) dạng list ----------------------
fn menu_var_c2_height(spec: &Value) -> f32 {
    34.0 + ga(spec, "commands").len().max(1) as f32 * 64.0
}
fn menu_var_c2_draw(pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    let n = ga(spec, "commands").len();
    section_head(
        pm,
        f,
        CX0,
        y,
        CW,
        gs(spec, "group_name"),
        &format!("{} LỆNH", n),
    );
    let yy = y + 34.0;
    for (i, c) in ga(spec, "commands").iter().enumerate() {
        let row = yy + i as f32 * 64.0;
        tm(
            pm,
            f,
            &format!("/{}", gs(c, "name")),
            CX0,
            row + 28.0,
            15.0,
            true,
            ink(),
        );
        tmmax(
            pm,
            f,
            gs(c, "desc"),
            CX0,
            row + 50.0,
            CW - 90.0,
            11.0,
            false,
            mute(),
        );
        pill(
            pm,
            f,
            CX1,
            row + 18.0,
            &format!("R{}", gi(c, "role", 0)),
            mute(),
            mute().a(0.7),
        );
        if i + 1 < n {
            hline(pm, CX0, CX1, row + 64.0);
        }
    }
    yy + n as f32 * 64.0
}

// --- Dispatch ------------------------------------------------------------------
fn family_height(family: &str, spec: &Value, f: &Fonts) -> f32 {
    match family {
        "menu" => menu_height(spec),
        "scl-search" => scl_search_height(spec),
        "scl-media" => scl_media_height(spec),
        "stk-bang" => stk_bang_height(spec),
        "stk-dis" => stk_dis_height(spec),
        "stk-top" => rank_rows_height(ga(spec, "rows").len()),
        "tt-hoso" => tt_hoso_height(spec),
        "tt-pk" => tt_pk_height(spec),
        "tt-bxh" => rank_rows_height(ga(spec, "rows").len()),
        "rank" => rank_height(spec),
        "mybank" => mybank_height(spec),
        "checkapi" => checkapi_height(spec),
        "info" => info_height(spec),
        "tb" => tb_height(spec),
        "ask" => ask_height(spec, f),
        "welcome" => welcome_height(spec),
        "anti" => anti_height(spec),
        "status" => status_height(spec),
        "theme" => theme_height(spec),
        "topchat" => rank_rows_height(ga(spec, "rows").len()),
        "vip" => vip_height(spec),
        "caro" => caro_height(spec),
        "sam" => sam_height(spec),
        "menu-var-a" => menu_var_a_height(spec),
        "menu-var-b" => menu_var_b_height(spec),
        "menu-var-c1" => menu_var_c1_height(spec),
        "menu-var-c2" => menu_var_c2_height(spec),
        _ => 200.0,
    }
}

fn family_draw(family: &str, pm: &mut Pixmap, f: &Fonts, spec: &Value, y: f32) -> f32 {
    match family {
        "menu" => menu_draw(pm, f, spec, y),
        "scl-search" => scl_search_draw(pm, f, spec, y),
        "scl-media" => scl_media_draw(pm, f, spec, y),
        "stk-bang" => stk_bang_draw(pm, f, spec, y),
        "stk-dis" => stk_dis_draw(pm, f, spec, y),
        "stk-top" => rank_rows_draw(pm, f, spec, y, gs(spec, "title"), gs(spec, "meta"), "sub", "value"),
        "tt-hoso" => tt_hoso_draw(pm, f, spec, y),
        "tt-pk" => tt_pk_draw(pm, f, spec, y),
        "tt-bxh" => rank_rows_draw(pm, f, spec, y, gs(spec, "title"), gs(spec, "meta"), "sub", "value"),
        "rank" => rank_draw(pm, f, spec, y),
        "mybank" => mybank_draw(pm, f, spec, y),
        "checkapi" => checkapi_draw(pm, f, spec, y),
        "info" => info_draw(pm, f, spec, y),
        "tb" => tb_draw(pm, f, spec, y),
        "ask" => ask_draw(pm, f, spec, y),
        "welcome" => welcome_draw(pm, f, spec, y),
        "anti" => anti_draw(pm, f, spec, y),
        "status" => status_draw(pm, f, spec, y),
        "theme" => theme_draw(pm, f, spec, y),
        "topchat" => rank_rows_draw(pm, f, spec, y, gs(spec, "title"), gs(spec, "meta"), "sub", "value"),
        "vip" => vip_draw(pm, f, spec, y),
        "caro" => caro_draw(pm, f, spec, y),
        "sam" => sam_draw(pm, f, spec, y),
        "menu-var-a" => menu_var_a_draw(pm, f, spec, y),
        "menu-var-b" => menu_var_b_draw(pm, f, spec, y),
        "menu-var-c1" => menu_var_c1_draw(pm, f, spec, y),
        "menu-var-c2" => menu_var_c2_draw(pm, f, spec, y),
        _ => {
            t(pm, f, "Chưa có mẫu cho họ này", CX0, y + 20.0, 15.0, false, mute());
            y + 40.0
        }
    }
}

/// Vẽ 1 card theo TEMPLATE 1 mẫu duy nhất. `spec.family` = tên họ
/// (menu, scl-search, ...). Trả PNG bytes.
pub fn render_unified(spec: &Value) -> Result<Vec<u8>, String> {
    // Màu chữ random cho lần render này (xem TEXT_COLORS ở trên).
    TEXT_COLORS.with(|c| c.set(Some(random_text_colors(render_seed()))));
    let family = gs(spec, "family");
    let family = if family.is_empty() { "menu" } else { family };
    let no_footer = family == "tb";
    let fonts = Fonts::load();
    let body_h = family_height(family, spec, &fonts);
    let extra = if no_footer { NOFOOT_EXTRA } else { FOOT_EXTRA };
    let h = (BODY_TOP + body_h + extra).max(230.0) as u32;
    let (mut pm, fonts) = shell(h);
    header(&mut pm, &fonts, spec);
    family_draw(family, &mut pm, &fonts, spec, BODY_TOP);
    if !no_footer {
        footer(&mut pm, &fonts, h as f32, spec);
    }
    encode_png(&pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png_size(png: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(png).expect("decode png");
        (img.width(), img.height())
    }

    /// Shell thống nhất: menu mẫu render đúng khổ 750, nền phẳng
    /// #0a0f1a ở góc. Màu chữ nay random theo seed (user 2026-12-05
    /// 19:05) nên 2 lần render KHÔNG còn byte-identical — chỉ assert
    /// khổ + nền, không assert bằng byte.
    #[test]
    fn unified_menu_renders_750_va_on_dinh() {
        let spec = json!({
            "family": "menu", "name": "Wuang", "chip": "MENU",
            "footer": "Dùng /menu để xem tất cả",
            "groups": [
                {"name": "Anti", "count": 24, "icon": "★"},
                {"name": "Game", "count": 5, "icon": "♪"}
            ]
        });
        let png1 = render_unified(&spec).expect("unified menu");
        assert_eq!(png_size(&png1).0, 750);
        let png2 = render_unified(&spec).expect("unified menu lan 2");
        assert_eq!(png_size(&png2).0, 750);
        let img = image::load_from_memory(&png1).expect("decode png").to_rgba8();
        let px = img.get_pixel(0, 0);
        assert_eq!((px[0], px[1], px[2]), (0x0a, 0x0f, 0x1a));
        // Khung trong #101c2e tại (100, 20) — trong khung, ngoài vùng
        // header; (20, 20) nằm trên góc bo AA nên không assert ở đó.
        let px = img.get_pixel(100, 20);
        assert_eq!((px[0], px[1], px[2]), (0x10, 0x1c, 0x2e));
    }
}
