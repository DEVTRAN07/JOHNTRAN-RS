//! /mybank — thẻ QR ngân hàng (VietQR): mã QR BIDV + 3 mẫu nền, chọn
//! bằng `/mybank <1-3>` (lưu chung 1 lựa chọn, xem `commands::mybank`).
//!
//! Layout (thẻ dọc 1080x2160, ảnh nền nhúng 1080x1080 cover-crop giữa):
//! nền vuông -> scale 2.0, cắt giữa theo chiều ngang, mỗi bên 540px.
//! Mỗi mẫu có bảng trắng + tọa độ QR riêng (đo từ ảnh thật, xem
//! [`template_layout`]); QR VUÔNG (530–580, rộng = cao, ~1.3x so với
//! bản đầu 420), căn giữa bảng cả ngang lẫn dọc (lề trên = lề dưới),
//! cạnh trên dưới cằm, không che mặt.
//! 3 dòng chữ dưới QR (font 34/30/30, cách đáy QR +34/+72/+110) vẫn
//! trong bảng.
//! - 3 dòng thông tin dưới QR, chữ tối trên nền bảng trắng (đọc được):
//!   "Ngân hàng: BIDV" / "Chủ TK: TRẦN ĐÌNH QUANG" / "STK: 8886017694"
//!   (dòng 3 là số tài khoản thật do user cung cấp 13:05, xem
//!   [`MYBANK_DISPLAY_CODE`] — KHÔNG phải số decode từ payload; ảnh QR
//!   giữ nguyên, quét vẫn về đúng tài khoản qua SĐT liên kết).
//! - Tiêu đề "MYBANK" trắng + phụ đề "VIETQR • NAPAS 247" accent ở dải
//!   trên (y ~88): vùng này là tóc tối của nhân vật ở mẫu 1–3 (độ sáng
//!   trung bình ~60–105) nên chữ trắng đọc được; mẫu 4 trán bị cắt nên
//!   tiêu đề có thể chạm mặt — xem ghi chú ở [`template_layout`].
//!   Viền accent Aurora #62dcff.
//!
//! Ảnh nhúng base64 trong [`crate::mybank_assets`] (KHÔNG còn file ảnh
//! trong repo): 4 nền mẫu + mã QR BIDV crop. Render decode lúc chạy.
//!
//! Payload QR giải mã bằng `rqrr` rồi parse TLV EMVCo (VietQR dùng
//! field "38", GUID A000000727, sub "01" -> BIN "00" + mã định danh
//! "01"; tên chủ TK field "59" nếu có, không có thì dùng tên chủ bot).
//! Mã QR BIDV này `rqrr` KHÔNG đọc được (module chấm tròn + finder
//! hình tròn + logo ở giữa — đã kiểm chứng trên PNG gốc, crop, upscale
//! và JPEG cuối; cả OpenCV cũng thất bại, chỉ ZXing đọc được) nên
//! render dùng thông tin fallback đã verify từ payload (xem
//! [`crate::mybank_assets`]) khi `rqrr` thất bại. Decode lỗi -> vẫn vẽ
//! QR + 3 dòng từ fallback, không ghi sai thông tin.
//!
//! Chữ trên thẻ KHÔNG random màu (quy tắc random ở card khác): chữ nằm
//! trên bảng trắng / nền ảnh thật nên phải giữ màu tối cố định mới đọc
//! được — cùng lý do style 4 Pastel giữ bảng màu tối riêng.

use crate::mybank_assets;
use crate::theme::*;
use tiny_skia::Pixmap;

/// Kích thước thẻ.
pub const MYBANK_W: u32 = 1080;
pub const MYBANK_H: u32 = 2160;

/// Số tài khoản hiển thị ở dòng 3 trên thẻ (số thật do user cung cấp
/// 13:05) — THAY CHO số decode từ payload QR (payload chỉ có SĐT liên
/// kết). Ảnh QR giữ nguyên: quét mã vẫn về đúng tài khoản qua SĐT.
/// Hằng số này cố tình để dạng text (số này vốn in công khai trên thẻ).
pub const MYBANK_DISPLAY_CODE: &str = "8886017694";

/// Dòng 3 trên thẻ: luôn "STK: 8886017694".
pub fn display_code_line() -> String {
    format!("STK: {MYBANK_DISPLAY_CODE}")
}

/// Số mẫu nền (1 = Civitai mặc định).
pub const MYBANK_TEMPLATE_COUNT: u8 = 3;
/// Mẫu mặc định.
pub const DEFAULT_MYBANK_TEMPLATE: u8 = 1;

/// Kẹp số mẫu về khoảng hợp lệ (số ngoài khoảng -> mẫu mặc định).
pub fn clamp_mybank_template(n: u8) -> u8 {
    if (1..=MYBANK_TEMPLATE_COUNT).contains(&n) {
        n
    } else {
        DEFAULT_MYBANK_TEMPLATE
    }
}

/// Bố cục của 1 mẫu nền (đo từ ảnh thật, theo tọa độ thẻ 1080x2160 sau
/// cover-crop giữa).
pub struct MybankLayout {
    /// Giữa bảng trắng theo chiều ngang (tâm QR + tâm 3 dòng chữ).
    pub paper_cx: f32,
    /// Mép trên bảng trắng (QR không được cao hơn).
    pub paper_top: f32,
    /// Mép dưới bảng trắng (dòng chữ cuối không được thấp hơn).
    pub paper_bottom: f32,
    /// Cằm nhân vật (QR không được cao hơn — chống che mặt).
    pub chin_y: f32,
    /// Chiều rộng = chiều cao mã QR vẽ lên thẻ (ảnh QR gốc 460x544
    /// được đệm trắng thành vuông 544x544 qua `square_pad_white`,
    /// không méo).
    pub qr_w: f32,
    /// Y cạnh trên mã QR.
    pub qr_y: f32,
}

/// Bố cục từng mẫu (đo từ ảnh thật, xem ghi chú từng mẫu):
/// - Mẫu 1 Civitai (1080x1080): bảng x 0..1043, y 1199..1993, giữa
///   522; cằm ~1114. QR vuông 560 tại y 1257 (căn giữa dọc bảng: lề
///   trên/dưới đều 58px; dưới cằm 143px; 3 dòng chữ tới ~1935).
/// - Mẫu 2 Genie (600x600, tường sơn màu): bảng kem, hơi nghiêng,
///   x 0..~970 (mép trái bị cắt bởi cạnh thẻ), y ~1281..2074, giữa
///   490; cằm ~864. QR vuông 530 tại y 1343 (căn giữa dọc bảng: lề
///   trên/dưới đều 54px). Lưu ý: bảng màu kem nên khối
///   trắng của QR hiện rõ như miếng dán — vẫn đọc tốt.
/// - Mẫu 3 SeaArt (768x768, tóc đen 2 bím): bảng x -160..1356 (tràn
///   2 mép thẻ), y 1125..2157, giữa 540; cằm ~1069. Vùng trên của bảng
///   hơi xám (độ sáng ~190) rồi trắng dần xuống dưới — QR trắng + chữ
///   tối vẫn đọc được. QR vuông 580 tại y 1292 (căn giữa dọc bảng:
///   lề trên/dưới đều 167px).
pub fn template_layout(template: u8) -> MybankLayout {
    match clamp_mybank_template(template) {
        2 => MybankLayout {
            paper_cx: 490.0,
            paper_top: 1289.0,
            paper_bottom: 2045.0,
            chin_y: 864.0,
            qr_w: 530.0,
            qr_y: 1343.0,
        },
        3 => MybankLayout {
            paper_cx: 540.0,
            paper_top: 1125.0,
            paper_bottom: 2157.0,
            chin_y: 1069.0,
            qr_w: 580.0,
            qr_y: 1292.0,
        },
        _ => MybankLayout {
            paper_cx: 522.0,
            paper_top: 1199.0,
            paper_bottom: 1993.0,
            chin_y: 1114.0,
            qr_w: 560.0,
            qr_y: 1257.0,
        },
    }
}

/// Màu chữ tối trên bảng trắng + màu tiêu đề/viền.
const INK_DARK: &str = "#16233a";
const ACCENT: &str = "#62dcff";

/// Thông tin decode được từ payload VietQR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VietQrInfo {
    /// Tên ngân hàng hiển thị (vd "BIDV"), hoặc "Ngân hàng <BIN>" khi
    /// BIN chưa có trong bảng.
    pub bank: String,
    /// Tên chủ tài khoản: field "59" nếu payload có, không thì tên chủ
    /// bot (chủ của mã QR này).
    pub holder: String,
    /// Mã định danh thụ hưởng trong field "38" -> "01" -> "01": số tài
    /// khoản (toàn chữ số) hoặc SĐT (10–11 chữ số, bắt đầu bằng 0)
    /// hoặc mã QR ID (chữ + số, vd mã 13 ký tự).
    pub code: String,
    /// true = `code` là số tài khoản thật (toàn chữ số) -> ghi "Số TK".
    pub code_is_account: bool,
    /// true = `code` là số điện thoại (10–11 chữ số, bắt đầu bằng 0)
    /// -> ghi nhãn "STK" (user chốt 13:03: hiển thị số này với nhãn
    /// STK, số giữ nguyên).
    pub code_is_phone: bool,
}

/// Nhãn cho dòng mã định danh trên thẻ: mã dạng SĐT và STK thật đều
/// ghi "STK" (user chốt 13:03), mã QR ID ghi "Mã VietQR".
pub fn code_label(info: &VietQrInfo) -> &'static str {
    if info.code_is_phone {
        "STK"
    } else if info.code_is_account {
        "Số TK"
    } else {
        "Mã VietQR"
    }
}

/// Tên chủ của mã QR này (payload QR thật không có field "59" nên dùng
/// tên chủ bot — đã xác nhận, không đoán).
pub const MYBANK_HOLDER_NAME: &str = "TRẦN ĐÌNH QUANG";

/// Tên ngân hàng theo mã BIN 6 số (NAPAS). Chỉ các ngân hàng đã kiểm
/// chứng (vd 970422 = MB, 970416 = ACB, 970418 = BIDV — tra từ danh
/// mục VietQR/SBV); BIN lạ -> None (caller tự ghi "Ngân hàng <BIN>"),
/// không đoán.
pub fn bank_name_for_bin(bin: &str) -> Option<&'static str> {
    Some(match bin {
        "970400" => "SaigonBank",
        "970403" => "Sacombank",
        "970405" => "Agribank",
        "970407" => "Techcombank",
        "970409" => "Bac A Bank",
        "970414" => "OceanBank",
        "970415" => "VietinBank",
        "970416" => "ACB",
        "970418" => "BIDV",
        "970419" => "NCB",
        "970421" => "VRB",
        "970422" => "MB",
        "970423" => "TPBank",
        "970424" => "SHB",
        "970426" => "MSB",
        "970431" => "Eximbank",
        "970432" => "VPBank",
        "970436" => "Vietcombank",
        "970437" => "HDBank",
        "970440" => "SeABank",
        "970441" => "VIB",
        "970448" => "OCB",
        _ => return None,
    })
}

/// Parse 1 chuỗi TLV EMVCo: mỗi field = ID(2) + độ dài(2 chữ số) +
/// value. Sai định dạng -> dừng, trả những field đã parse được.
fn parse_tlv(data: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = data.as_bytes();
    let mut i = 0usize;
    while i + 4 <= b.len() {
        let id = &data[i..i + 2];
        let len: usize = match data[i + 2..i + 4].parse() {
            Ok(n) => n,
            Err(_) => break,
        };
        let start = i + 4;
        let end = start.saturating_add(len);
        if end > b.len() {
            break;
        }
        out.push((id.to_string(), data[start..end].to_string()));
        i = end;
    }
    out
}

/// Giải mã payload VietQR (chuỗi EMVCo) -> thông tin NH / chủ TK / mã.
/// BIN + mã định danh là bắt buộc; tên chủ TK lấy field "59" nếu có,
/// không có thì dùng tên chủ bot ([`MYBANK_HOLDER_NAME`]) — payload QR
/// thật của user không có field "59". Mã định danh có thể là STK (toàn
/// chữ số), SĐT (10–11 chữ số, bắt đầu bằng 0) hoặc mã QR ID (chữ +
/// số) — phân biệt bằng [`VietQrInfo::code_is_phone`] /
/// [`VietQrInfo::code_is_account`]; mã dạng SĐT ghi nhãn "STK" theo
/// yêu cầu của user (số giữ nguyên), mã QR ID ghi "Mã VietQR".
/// Thiếu BIN/mã thì trả None (không đoán mò).
pub fn decode_vietqr_payload(payload: &str) -> Option<VietQrInfo> {
    let top = parse_tlv(payload);
    let acct = top.iter().find(|(id, _)| id == "38")?.1.clone();
    let sub = parse_tlv(&acct);
    let guid = sub.iter().find(|(id, _)| id == "00")?.1.clone();
    if guid != VIETQR_GUID {
        return None;
    }
    let bene = sub.iter().find(|(id, _)| id == "01")?.1.clone();
    let bene_sub = parse_tlv(&bene);
    let bin = bene_sub
        .iter()
        .find(|(id, _)| id == "00")?
        .1
        .trim()
        .to_string();
    let code = bene_sub
        .iter()
        .find(|(id, _)| id == "01")?
        .1
        .trim()
        .to_string();
    if bin.is_empty() || code.is_empty() {
        return None;
    }
    let holder = top
        .iter()
        .find(|(id, _)| id == "59")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| MYBANK_HOLDER_NAME.to_string());
    let bank = match bank_name_for_bin(&bin) {
        Some(name) => name.to_string(),
        None => format!("Ngân hàng {bin}"),
    };
    let code_is_account = !code.is_empty() && code.chars().all(|c| c.is_ascii_digit());
    let code_is_phone = code_is_account
        && (code.len() == 10 || code.len() == 11)
        && code.starts_with('0');
    Some(VietQrInfo {
        bank,
        holder,
        code,
        code_is_account,
        code_is_phone,
    })
}

/// GUID VietQR (NAPAS) trong sub-field "00" của merchant account info.
const VIETQR_GUID: &str = "A000000727";

/// Thông tin fallback cho mã QR nhúng — kết quả giải mã payload thật đã
/// verify (xem [`mybank_assets`]); dùng khi `rqrr` decode runtime thất
/// bại (mã QR này `rqrr` không đọc được).
fn fallback_info() -> VietQrInfo {
    VietQrInfo {
        bank: mybank_assets::QR_FALLBACK_BANK.to_string(),
        holder: mybank_assets::QR_FALLBACK_HOLDER.to_string(),
        code: mybank_assets::fallback_code(),
        code_is_account: false,
        code_is_phone: mybank_assets::QR_FALLBACK_CODE_IS_PHONE,
    }
}

/// Giải mã nội dung QR trong bytes ảnh (jpeg/png) bằng rqrr.
/// Không có QR / ảnh lỗi -> None (không Err — caller tự fallback).
pub fn decode_qr_payload_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let gray = img.to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();
    for grid in &grids {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                return Some(content);
            }
        }
    }
    None
}

/// Cover-crop ảnh về đúng (w, h): resize theo cạnh lớn hơn rồi crop giữa
/// (cùng cách `cover_resize` trong render.rs).
fn cover_crop(img: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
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

/// Đệm ảnh thành hình vuông bằng nền trắng, căn giữa (user 13:24: QR
/// phải vuông vắn, chỉnh chu). Ảnh QR gốc 460x544 (chữ nhật đứng) ->
/// 544x544: đệm trắng 2 bên (42px mỗi bên), KHÔNG kéo méo nên module
/// QR giữ đúng tỉ lệ, vẫn quét được; logo VietQR/napas ở dải dưới giữ
/// nguyên vị trí. Ảnh đã vuông thì trả về như cũ.
fn square_pad_white(img: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let side = w.max(h);
    if w == h {
        return img.clone();
    }
    let mut out =
        image::RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
    let ox = (side - w) / 2;
    let oy = (side - h) / 2;
    image::imageops::overlay(&mut out, img, ox as i64, oy as i64);
    out
}

/// Vẽ thẻ /mybank (mẫu mặc định 1), trả PNG bytes.
pub fn render_mybank_card() -> Result<Vec<u8>, String> {
    render_mybank_card_template(DEFAULT_MYBANK_TEMPLATE)
}

/// Vẽ thẻ /mybank với mẫu nền cho trước (1..=MYBANK_TEMPLATE_COUNT,
/// số ngoài khoảng -> mẫu 1), trả PNG bytes.
pub fn render_mybank_card_template(template: u8) -> Result<Vec<u8>, String> {
    render_mybank_card_template_styled(template, false)
}

/// Như `render_mybank_card_template` nhưng `flat = true` vẽ style
/// "Aurora Flat" (menuStyle 7 / "flat": true): viền hairline + mono.
/// Mặc định (flat = false) là Aurora cũ.
pub fn render_mybank_card_template_styled(
    template: u8,
    flat: bool,
) -> Result<Vec<u8>, String> {
    let pm = render_mybank_card_pixmap_styled(template, flat)?;
    encode_png(&pm)
}

/// Vẽ thẻ /mybank thành Pixmap (không encode) — để dispatch arm JPEG
/// (`render.rs`) encode JPEG trực tiếp, khỏi vòng PNG Best -> decode ->
/// JPEG: đo perf3 2026-11-30, thẻ 1080x2160 encode PNG Best 3869ms +
/// decode + JPEG 271ms, trong khi JPEG trực tiếp chỉ 211ms và ra
/// byte-identical với đường cũ (đã verify). QR trong thẻ đã là JPEG
/// khi gửi đi từ trước (qua `render_jpeg_to_temp`) nên đổi này không
/// đổi chất lượng quét QR.
pub fn render_mybank_card_pixmap(template: u8) -> Result<Pixmap, String> {
    render_mybank_card_pixmap_styled(template, false)
}

/// Như `render_mybank_card_pixmap` nhưng `flat = true` vẽ style
/// "Aurora Flat": ảnh nền + QR thật giữ nguyên 100%, chỉ đổi dòng phụ
/// đề sang mono đậm accent, STK sang mono đậm, viền accent 5px thành
/// hairline trắng 0.30 dày 1.5px. (xem DESIGN.md vòng nâng cấp.)
pub fn render_mybank_card_pixmap_styled(
    template: u8,
    flat: bool,
) -> Result<Pixmap, String> {
    let layout = template_layout(template);
    let fonts = Fonts::load();
    let mut pm = new_pixmap(MYBANK_W, MYBANK_H);

    // Ảnh QR nhúng + thông tin decode được (rqrr trước, fallback đã
    // verify sau — mã QR này rqrr không đọc được nên thực tế luôn đi
    // nhánh fallback; xem ghi chú ở đầu file).
    let qr_bytes = mybank_assets::qr_jpeg_bytes();
    let qr_img: Option<image::RgbaImage> = image::load_from_memory(&qr_bytes)
        .ok()
        .map(|img| square_pad_white(&img.to_rgba8()));
    let info: Option<VietQrInfo> = decode_qr_payload_from_bytes(&qr_bytes)
        .and_then(|payload| decode_vietqr_payload(&payload))
        .or_else(|| Some(fallback_info()));

    // Nền: ảnh mẫu đã chọn nhúng cover, thiếu/hỏng thì gradient Aurora +
    // panel trắng (không xảy ra với asset nhúng, chỉ phòng thủ).
    let bg: Option<image::RgbaImage> = image::load_from_memory(&mybank_assets::bg_jpeg_bytes_for(template))
        .ok()
        .map(|img| img.to_rgba8());
    if let Some(bg) = &bg {
        let cov = cover_crop(bg, MYBANK_W, MYBANK_H);
        blend_image_clipped(&mut pm, &cov, 0, 0, 1.0, Clip::None);
    } else {
        paint_aurora_background(&mut pm, MYBANK_W, MYBANK_H);
        // Panel trắng giữa để QR + chữ đọc được trên nền gradient.
        fill_round_rect(
            &mut pm,
            170.0,
            860.0,
            740.0,
            1080.0,
            28.0,
            Rgba::from_hex("#ffffff", 0.96),
        );
    }

    // Tiêu đề nhỏ ở dải trên (trên đỉnh đầu nhân vật — vùng này là tóc
    // tối nên chữ trắng đọc được, đã đo độ sáng trung bình ~95–105).
    let white = Rgba::from_hex("#ffffff", 1.0);
    let accent = Rgba::from_hex(ACCENT, 1.0);
    draw_text(
        &mut pm,
        &fonts,
        // Flat: tiêu đề sans đậm như mẫu duyệt; Aurora cũ giữ
        // "display_bold" như trước (pick() map về regular).
        if flat { "JT-Bold" } else { "display_bold" },
        "MYBANK",
        (MYBANK_W / 2) as f32,
        88.0,
        46.0,
        white,
        "center",
    );
    draw_text(
        &mut pm,
        &fonts,
        // Flat: dòng phụ đề mono đậm accent (nhịp 2 font); Aurora cũ
        // giữ "regular" như trước.
        if flat { "JT-Mono-Bold" } else { "regular" },
        "VIETQR • NAPAS 247",
        (MYBANK_W / 2) as f32,
        126.0,
        22.0,
        accent,
        "center",
    );

    // Mã QR: vẽ lên đúng vùng bảng trắng, căn giữa bảng (tọa độ đo
    // riêng từng mẫu, xem `template_layout` — QR VUÔNG 530–580, đã đệm
    // trắng nên rộng = cao, cạnh trên dưới cằm, không che mặt; khối
    // QR + 3 dòng chữ căn giữa dọc bảng, lề trên = lề dưới).
    if let Some(qr) = &qr_img {
        let (qw, qh) = qr.dimensions();
        let scale = layout.qr_w / qw as f32;
        let dw = layout.qr_w as u32;
        let dh = ((qh as f32 * scale).round() as u32).max(1);
        let resized =
            image::imageops::resize(qr, dw, dh, image::imageops::FilterType::Triangle);
        let qx = (layout.paper_cx - (dw as f32) / 2.0) as i32;
        let qy = layout.qr_y as i32;
        blend_image_clipped(&mut pm, &resized, qx, qy, 1.0, Clip::None);

        // 3 dòng thông tin dưới QR (rqrr thất bại thì dùng fallback đã
        // verify nên luôn có; dòng 3 là STK hiển thị, xem
        // `display_code_line`). Font nhỏ hơn + khoảng cách gọn hơn bản
        // đầu để QR to (530–580) + chữ vẫn nằm trong bảng.
        if let Some(info) = &info {
            let ink = Rgba::from_hex(INK_DARK, 1.0);
            let cx = layout.paper_cx;
            let qr_bottom = qy as f32 + dh as f32;
            draw_text_fit(
                &mut pm,
                &fonts,
                if flat { "JT-Bold" } else { "bold" },
                &format!("Ngân hàng: {}", info.bank),
                cx,
                qr_bottom + 34.0,
                34.0,
                ink,
                "center",
                520.0,
            );
            draw_text_fit(
                &mut pm,
                &fonts,
                "regular",
                &format!("Chủ TK: {}", info.holder),
                cx,
                qr_bottom + 72.0,
                30.0,
                ink,
                "center",
                520.0,
            );
            // Flat: STK là mã → mono đậm (nhịp 2 font).
            draw_text_fit(
                &mut pm,
                &fonts,
                if flat { "JT-Mono-Bold" } else { "bold" },
                &display_code_line(),
                cx,
                qr_bottom + 110.0,
                30.0,
                ink,
                "center",
                480.0,
            );
        }
    } else {
        return Err("Không decode được ảnh mã QR nhúng".to_string());
    }

    // Viền quanh thẻ — Flat: hairline trắng 0.30, 1.5px (gốc: viền
    // accent 5px).
    if flat {
        stroke_round_rect(
            &mut pm,
            10.0,
            10.0,
            (MYBANK_W - 20) as f32,
            (MYBANK_H - 20) as f32,
            36.0,
            Rgba(255, 255, 255, 0.30),
            1.5,
        );
    } else {
        stroke_round_rect(
            &mut pm,
            10.0,
            10.0,
            (MYBANK_W - 20) as f32,
            (MYBANK_H - 20) as f32,
            36.0,
            Rgba::from_hex(ACCENT, 1.0),
            5.0,
        );
    }

    Ok(pm)
}

/// Spec JSON cho dispatch `canvas::render_png` (`"type": "mybank"`,
/// mẫu mặc định 1).
pub fn mybank_spec() -> serde_json::Value {
    mybank_spec_for(DEFAULT_MYBANK_TEMPLATE)
}

/// Spec JSON với mẫu nền cho trước.
pub fn mybank_spec_for(template: u8) -> serde_json::Value {
    serde_json::json!({ "type": "mybank", "template": clamp_mybank_template(template) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    /// Payload VietQR mẫu (tự dựng theo chuẩn EMVCo, không phải QR thật
    /// của user): GUID VietQR + BIN + mã định danh + tên chủ TK (tùy
    /// chọn — None để kiểm tra fallback tên chủ bot).
    fn sample_payload_with(bin: &str, code: &str, holder: Option<&str>) -> String {
        // "38" = merchant account info: "00" GUID (len 10) + "01"
        // beneficiary (len = "00" BIN 6 + "01" mã).
        let bene_inner = format!("0006{}01{:02}{}", bin, code.len(), code);
        let acct_inner = format!("0010{}01{:02}{}", VIETQR_GUID, bene_inner.len(), bene_inner);
        let mut payload = format!(
            "00020101021138{:02}{}5204000053037045802VN",
            acct_inner.len(),
            acct_inner
        );
        if let Some(h) = holder {
            payload.push_str(&format!("59{:02}{}", h.len(), h));
        }
        payload.push_str("6304ABCD");
        payload
    }

    /// Payload VietQR mẫu cũ: BIN ACB 970416 + STK + tên chủ TK.
    fn sample_payload() -> String {
        sample_payload_with("970416", "1234567", Some("TRAN QUANG"))
    }

    #[test]
    fn parse_tlv_dung_chuan_emvco() {
        let fields = parse_tlv("000201010211");
        assert_eq!(
            fields,
            vec![
                ("00".to_string(), "01".to_string()),
                ("01".to_string(), "11".to_string()),
            ]
        );
        // Rác cuối -> dừng, giữ field đã parse.
        assert_eq!(parse_tlv("000201ZZ").len(), 1);
        assert!(parse_tlv("").is_empty());
    }

    #[test]
    fn decode_vietqr_payload_mau_tra_dung_thong_tin() {
        let info = decode_vietqr_payload(&sample_payload()).expect("decode được");
        assert_eq!(info.bank, "ACB");
        assert_eq!(info.holder, "TRAN QUANG");
        assert_eq!(info.code, "1234567");
        assert!(info.code_is_account);
        assert!(!info.code_is_phone);
        assert_eq!(code_label(&info), "Số TK");
    }

    #[test]
    fn decode_vietqr_ma_sdt_ghi_nhan_stk() {
        // Mã BIDV dạng SĐT (10 chữ số, bắt đầu bằng 0), không có field
        // "59" -> tên chủ TK fallback tên chủ bot, nhãn "STK" (user
        // chốt: hiển thị số này với nhãn STK, số giữ nguyên).
        let payload = sample_payload_with("970418", "0347000000", None);
        let info = decode_vietqr_payload(&payload).expect("decode được");
        assert_eq!(info.bank, "BIDV");
        assert_eq!(info.holder, MYBANK_HOLDER_NAME);
        assert!(info.code_is_phone);
        assert_eq!(code_label(&info), "STK");
    }

    #[test]
    fn decode_vietqr_sai_guid_tra_none() {
        let bad = sample_payload().replace(VIETQR_GUID, "A000000000");
        assert!(decode_vietqr_payload(&bad).is_none());
        assert!(decode_vietqr_payload("000201010211").is_none());
        assert!(decode_vietqr_payload("").is_none());
    }

    #[test]
    fn bank_name_for_bin_biet_acb_mb_bidv_khong_biet_bin_la() {
        assert_eq!(bank_name_for_bin("970416"), Some("ACB"));
        assert_eq!(bank_name_for_bin("970422"), Some("MB"));
        assert_eq!(bank_name_for_bin("970418"), Some("BIDV"));
        assert_eq!(bank_name_for_bin("970436"), Some("Vietcombank"));
        assert_eq!(bank_name_for_bin("970499"), None);
    }

    #[test]
    fn decode_qr_png_that_tra_payload() {
        // QR thật do crate `qrcode` tạo (dev-dependency) từ payload mẫu.
        let code = qrcode::QrCode::new(sample_payload()).unwrap();
        let img = code
            .render::<image::Luma<u8>>()
            .min_dimensions(400, 400)
            .build();
        let mut png = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let found = decode_qr_payload_from_bytes(&png).expect("decode được");
        assert_eq!(found, sample_payload());
        assert!(decode_qr_payload_from_bytes(b"khong phai anh").is_none());
    }

    #[test]
    fn asset_nhung_decode_dung_anh_va_fallback_dung_bidv() {
        // Asset nhúng base64 decode ra ảnh đúng kích thước (nền 1080x1080,
        // QR 460x544). Fallback đã verify từ payload QR thật: BIDV, chủ
        // TK là tên chủ bot, mã là SĐT (chỉ assert hình dạng, không ghi
        // số thật vào source).
        let bg = image::load_from_memory(&mybank_assets::bg_jpeg_bytes())
            .expect("nền nhúng là JPEG hợp lệ");
        assert_eq!(bg.dimensions(), (1080, 1080));
        let qr = image::load_from_memory(&mybank_assets::qr_jpeg_bytes())
            .expect("QR nhúng là JPEG hợp lệ");
        assert_eq!(qr.dimensions(), (460, 544));
        let info = fallback_info();
        assert_eq!(info.bank, "BIDV");
        assert_eq!(info.holder, MYBANK_HOLDER_NAME);
        assert!(info.code_is_phone);
        assert!(!info.code_is_account);
        assert_eq!(info.code.len(), 10);
        assert!(info.code.starts_with('0'));
        assert!(info.code.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(code_label(&info), "STK");
    }

    #[test]
    fn render_mybank_card_ra_png_dung_kich_thuoc() {
        let png = render_mybank_card().expect("render được thẻ mybank");
        assert!(!png.is_empty());
        let img = image::load_from_memory(&png).expect("PNG hợp lệ");
        assert_eq!(img.dimensions(), (MYBANK_W, MYBANK_H));
    }

    #[test]
    fn display_code_line_la_stk_8886017694() {
        // Dòng 3 trên thẻ là STK thật do user cung cấp (13:05), không
        // phải số decode từ payload (payload chỉ có SĐT liên kết).
        assert_eq!(MYBANK_DISPLAY_CODE, "8886017694");
        assert_eq!(display_code_line(), "STK: 8886017694");
    }

    #[test]
    fn clamp_template_ngoai_khoang_ve_1() {
        assert_eq!(clamp_mybank_template(0), DEFAULT_MYBANK_TEMPLATE);
        assert_eq!(clamp_mybank_template(5), DEFAULT_MYBANK_TEMPLATE);
        assert_eq!(clamp_mybank_template(255), DEFAULT_MYBANK_TEMPLATE);
        assert_eq!(clamp_mybank_template(3), 3);
    }

    #[test]
    fn square_pad_white_bien_anh_chu_nhat_thanh_vuong_khong_meo() {
        // Ảnh QR gốc 460x544 -> vuông 544x544, đệm trắng 2 bên.
        let img = image::RgbaImage::from_pixel(460, 544, image::Rgba([10, 20, 30, 255]));
        let sq = square_pad_white(&img);
        assert_eq!(sq.dimensions(), (544, 544));
        // Góc là nền trắng đệm; mép ảnh gốc bắt đầu ở x=42 (đệm đều 2 bên).
        assert_eq!(*sq.get_pixel(0, 0), image::Rgba([255, 255, 255, 255]));
        assert_eq!(*sq.get_pixel(42, 0), image::Rgba([10, 20, 30, 255]));
        assert_eq!(*sq.get_pixel(543, 543), image::Rgba([255, 255, 255, 255]));
        // Ảnh đã vuông thì giữ nguyên.
        assert_eq!(square_pad_white(&sq).dimensions(), (544, 544));
    }

    #[test]
    fn template_layout_qr_va_chu_nam_trong_bang_khong_che_mat() {
        // QR VUÔNG (rộng = cao, sau `square_pad_white`) + 3 dòng chữ
        // (tới đáy QR + 110 + ~8) phải nằm trọn trong bảng, QR không
        // cao hơn mép bảng/cằm; khối QR + chữ căn giữa dọc bảng
        // (lề trên = lề dưới, sai số làm tròn <= 1px).
        for t in 1..=MYBANK_TEMPLATE_COUNT {
            let l = template_layout(t);
            let qr_h = l.qr_w;
            assert!(l.qr_y >= l.paper_top, "mau {t}: QR cao hon mep bang");
            assert!(l.qr_y >= l.chin_y, "mau {t}: QR che mat");
            assert!(
                l.qr_y + qr_h + 110.0 + 8.0 <= l.paper_bottom,
                "mau {t}: chu tran khoi bang"
            );
            let top_margin = l.qr_y - l.paper_top;
            let bottom_margin =
                l.paper_bottom - (l.qr_y + qr_h + 110.0 + 8.0);
            assert!(
                (top_margin - bottom_margin).abs() <= 1.0,
                "mau {t}: le tren/duoi khong deu ({top_margin} vs {bottom_margin})"
            );
            let qx = l.paper_cx - l.qr_w / 2.0;
            assert!(
                qx >= -5.0 && qx + l.qr_w <= MYBANK_W as f32 + 5.0,
                "mau {t}: QR tran ngang"
            );
        }
    }
}
