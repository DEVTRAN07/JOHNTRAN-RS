//! /get qr — thẻ Canvas mã QR từ chữ/link (nền Aurora + QR đen trên
//! nền trắng vuông cân giữa + nội dung bên dưới).
//! Spec: { "type": "get-qr", "content": "..." }.
//! Mã QR tạo bằng crate `qrcode` (mức sửa lỗi M, quiet zone 4 module
//! chuẩn), vẽ từng module trực tiếp lên pixmap để nét và quét được —
//! không qua ảnh trung gian (tránh resize làm nhòe module).

use crate::theme::*;
use serde_json::Value;
use tiny_skia::Pixmap;

/// Nội dung tối đa của /get qr (ký tự) — QR version 40 mức M chứa
/// được 2331 byte; 500 ký tự UTF-8 tối đa 2000 byte nên luôn vừa.
pub const GETQR_MAX_CHARS: usize = 500;
/// Khổ thẻ như media-card: 750x527 (round(750*900/1280)).
pub const GETQR_CARD_W: u32 = 750;
pub const GETQR_CARD_H: u32 = 527;
/// Cạnh vùng vẽ QR (đã tính cả quiet zone).
const QR_SIDE: f32 = 320.0;
/// Quiet zone chuẩn QR: 4 module mỗi phía.
const QR_QUIET: usize = 4;

/// Tạo mã QR (mức sửa lỗi M) từ nội dung — lỗi khi nội dung rỗng,
/// quá dài hoặc không mã hóa được.
pub fn make_qr(content: &str) -> Result<qrcode::QrCode, String> {
    let content = content.trim();
    if content.is_empty() {
        return Err("Nội dung trống.".to_string());
    }
    if content.chars().count() > GETQR_MAX_CHARS {
        return Err(format!(
            "Nội dung quá dài (tối đa {GETQR_MAX_CHARS} ký tự)."
        ));
    }
    qrcode::QrCode::with_error_correction_level(content.as_bytes(), qrcode::EcLevel::M)
        .map_err(|e| format!("Không tạo được mã QR: {e}"))
}

/// Vẽ thẻ /get qr từ spec {"type":"get-qr","content":...}, trả PNG bytes.
/// Lỗi tạo QR (nội dung rỗng/quá dài) -> Err để router trả text fallback.
pub fn render_getqr_card(spec: &Value) -> Result<Vec<u8>, String> {
    let pm = render_getqr_card_pixmap(spec)?;
    encode_png(&pm)
}

/// Vẽ thẻ /get qr thành Pixmap (không encode) — để dispatch arm JPEG
/// (`render.rs`) encode JPEG trực tiếp, khỏi vòng PNG Best -> decode ->
/// JPEG: đo perf3 2026-11-30, thẻ 750x527 PNG Best 119ms + decode +
/// JPEG 27ms, JPEG trực tiếp chỉ 18ms và ra byte-identical với đường
/// cũ (đã verify). QR trong thẻ đã là JPEG khi gửi đi từ trước (qua
/// `render_jpeg_to_temp`) nên đổi này không đổi chất lượng quét QR.
pub fn render_getqr_card_pixmap(spec: &Value) -> Result<Pixmap, String> {
    let content = spec
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let code = make_qr(content)?;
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
    // Header: tiêu đề trái, badge phải (như media-card).
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "GET QR",
        pad,
        s(46.0),
        s(25.0),
        pal.ink,
        "left",
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT-Bold",
        "MÃ QR",
        w as f32 - pad,
        s(45.0),
        s(15.0),
        pal.accent,
        "right",
    );

    // Panel trắng vuông chứa QR, cân giữa thẻ.
    let panel_w = 360.0;
    let panel_h = 360.0;
    let panel_x = (w as f32 - panel_w) / 2.0;
    let panel_y = 76.0;
    fill_round_rect(
        &mut pm,
        panel_x,
        panel_y,
        panel_w,
        panel_h,
        s(14.0),
        Rgba::from_hex("#ffffff", 1.0),
    );

    // Mã QR: vẽ từng module đen lên nền trắng (quiet zone giữ trắng),
    // cạnh module chồng nhẹ 0.6px để không lọt khe sáng giữa các ô.
    let n = code.width();
    let total = n + QR_QUIET * 2;
    let cell = QR_SIDE / total as f32;
    let qr_x = panel_x + (panel_w - QR_SIDE) / 2.0;
    let qr_y = panel_y + (panel_h - QR_SIDE) / 2.0;
    let black = Rgba::from_hex("#000000", 1.0);
    for my in 0..n {
        for mx in 0..n {
            if code[(mx, my)] == qrcode::Color::Dark {
                fill_rect(
                    &mut pm,
                    qr_x + (mx + QR_QUIET) as f32 * cell,
                    qr_y + (my + QR_QUIET) as f32 * cell,
                    cell + 0.6,
                    cell + 0.6,
                    black,
                );
            }
        }
    }

    // Nội dung bên dưới panel (cắt "…" nếu dài), chân trang hướng dẫn quét.
    let cx = w as f32 / 2.0;
    draw_text_fit(
        &mut pm,
        &fonts,
        "JT",
        &sanitize_glyphs(content.trim()),
        cx,
        472.0,
        20.0,
        pal.ink,
        "center",
        700.0,
    );
    draw_text(
        &mut pm,
        &fonts,
        "JT",
        "Quét bằng camera điện thoại",
        cx,
        502.0,
        14.0,
        pal.accent,
        "center",
    );

    Ok(pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn spec(content: &str) -> Value {
        serde_json::json!({"type": "get-qr", "content": content})
    }

    fn png_size(bytes: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(bytes).expect("decode png");
        img.dimensions()
    }

    #[test]
    fn make_qr_rong_va_qua_dai_loi() {
        assert!(make_qr("").is_err());
        assert!(make_qr("   ").is_err());
        assert!(make_qr(&"a".repeat(GETQR_MAX_CHARS + 1)).is_err());
        assert!(make_qr(&"a".repeat(GETQR_MAX_CHARS)).is_ok());
    }

    #[test]
    fn render_the_ngan_giai_ma_duoc_bang_rqrr() {
        // Round-trip: vẽ thẻ rồi decode lại bằng rqrr (cùng đường decode
        // của mybank) — chứng minh QR trên thẻ quét được thật.
        let png = render_getqr_card(&spec("https://zalo.me/123456789"))
            .expect("render được");
        assert_eq!(png_size(&png), (GETQR_CARD_W, GETQR_CARD_H));
        let found = crate::mybank::decode_qr_payload_from_bytes(&png)
            .expect("rqrr decode được QR trên thẻ");
        assert_eq!(found, "https://zalo.me/123456789");
    }

    #[test]
    fn render_noi_dung_dai_500_ky_tu_giai_ma_duoc() {
        let content = "x".repeat(GETQR_MAX_CHARS);
        let png = render_getqr_card(&spec(&content)).expect("render được");
        let found = crate::mybank::decode_qr_payload_from_bytes(&png)
            .expect("rqrr decode được QR 500 ký tự");
        assert_eq!(found, content);
    }

    #[test]
    fn render_noi_dung_rong_tra_loi() {
        assert!(render_getqr_card(&spec("")).is_err());
        assert!(render_getqr_card(&serde_json::json!({"type": "get-qr"})).is_err());
    }
}
