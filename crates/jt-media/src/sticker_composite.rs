// Ghép ảnh người dùng + khung Discord thành sticker — bước ProcessStk của
// lệnh /stk (port `core/stkDiscordService.js` + `native/sticker-rs/src/lib.rs`,
// bỏ phần napi; chỉ ghép ảnh, KHÔNG gọi API Zalo).
//
// Luồng JS (core/stkDiscordService.js `processDiscordSticker`):
//   1. Resolve nguồn media: URL ảnh/sticker/GIF/video được reply, nếu không
//      reply media thì dùng avatar Zalo của người gửi lệnh (router làm bước
//      này, dùng `jt_commands::autocmds::stk_frame_url` để lấy URL khung).
//   2. Tải khung từ GitHub raw (DEVTRAN07/Discord-decor, 200 khung trong
//      `core/data/stkDiscord200.json`), tối đa 10 MB.
//   3. Nguồn tĩnh (PNG/JPG) + khung tĩnh (PNG) → đường nhanh tĩnh (file này):
//      ghép 1 khung 288x288 rồi mã hóa WebP. Nguồn/khung động (GIF/APNG/WebP
//      động/video) → đường FFmpeg `createWebp` (jt-media `media.rs`, chưa
//      port — router fallback khi hàm này trả lỗi `OutputTooLarge`).
//   4. Router upload ảnh đã ghép qua `jt_zalo::upload_sticker_image`, lấy
//      CDN URL bằng `pick_sticker_cdn_url`, rồi gửi bằng
//      `send_custom_sticker_url(build_sticker_url(cdn, format == webp))`.
//
// Hình học ghép (y hệt JS `createStaticPng` / Rust native
// `render_static_composition`, CANVAS_SIZE=288, AVATAR_SIZE=240, OFFSET=24):
//   - Ảnh gốc scale COVER (resize_to_fill, Lanczos3) vào ô vuông 240x240,
//     cắt thành HÌNH TRÒN bán kính 120 (viền khử răng cưa 1px), đặt ở (24,24).
//   - Khung scale FIT (giữ tỉ lệ + padding trong suốt) vào 288x288, căn
//     giữa, vẽ đè lên trên.
//   - Mã hóa WebP lossy theo thang chất lượng [92, 88, 84, 80]; mức đầu
//     tiên ≤ 480 KiB (32 KiB dưới giới hạn vận chuyển 512 KiB của Zalo)
//     thì thắng; không mức nào vừa → lỗi `OutputTooLarge` để router
//     fallback sang FFmpeg (y hệt JS `createStaticRust` trả null).
//
// Lưu ý hiệu năng: decode/resize/encode là CPU — caller chạy trong
// `spawn_blocking`, không chặn đường trả lời (xem docs/ARCHITECTURE.md).
// Ảnh 288x288 thường chỉ tốn ~10–30ms, vẫn trong tiêu chí <1s.

use image::imageops::{self, FilterType};
use image::{DynamicImage, GenericImageView, ImageReader, RgbaImage};
use std::io::Cursor;
use thiserror::Error;

/// Kích thước canvas đầu ra (JS `CANVAS_SIZE`).
pub const CANVAS_SIZE: u32 = 288;
/// Kích thước ô avatar vuông (JS `AVATAR_SIZE`).
pub const AVATAR_SIZE: u32 = 240;
/// Khoảng lệch của ô avatar so với góc canvas (JS `OFFSET` = (288-240)/2).
pub const OFFSET: u32 = 24;
/// Giới hạn byte đầu ra (JS `MAX_OUTPUT_BYTES` = 480 KiB, thấp hơn giới hạn
/// vận chuyển 512 KiB của Zalo 32 KiB).
pub const MAX_OUTPUT_BYTES: usize = 480 * 1024;
/// Giới hạn byte file khung (JS `MAX_DECORATION_BYTES` = 10 MB).
pub const MAX_FRAME_BYTES: usize = 10 * 1024 * 1024;
/// Thang chất lượng WebP mặc định (JS `createStaticRust`).
pub const DEFAULT_QUALITIES: [u8; 4] = [92, 88, 84, 80];

/// Định dạng ảnh đã ghép.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickerFormat {
    Webp,
}

impl StickerFormat {
    /// Content-Type để upload (router dùng khi gọi `upload_sticker_image`).
    pub fn content_type(&self) -> &'static str {
        match self {
            StickerFormat::Webp => "image/webp",
        }
    }
}

/// Ảnh sticker đã ghép xong, sẵn sàng upload.
#[derive(Debug, Clone)]
pub struct CompositedSticker {
    /// Bytes ảnh đã mã hóa.
    pub bytes: Vec<u8>,
    /// Định dạng (luôn WebP ở đường tĩnh này).
    pub format: StickerFormat,
    /// Chiều rộng (luôn bằng canvas, mặc định 288).
    pub width: u32,
    /// Chiều cao (luôn bằng canvas, mặc định 288).
    pub height: u32,
    /// Số byte của `bytes` (tiện so sánh với `MAX_OUTPUT_BYTES`).
    pub size: usize,
    /// Chất lượng WebP đã dùng (thang [92, 88, 84, 80]).
    pub quality: u8,
    /// Luôn false ở đường tĩnh (ảnh động đi đường FFmpeg).
    pub animated: bool,
}

impl CompositedSticker {
    pub fn content_type(&self) -> &'static str {
        self.format.content_type()
    }
}

/// Thông số ghép (mặc định đúng JS: canvas 288, avatar 240, offset 24).
#[derive(Debug, Clone)]
pub struct ComposeOptions {
    /// Kích thước canvas vuông (JS `CANVAS_SIZE`, kẹp 64–512).
    pub size: u32,
    /// Kích thước ô avatar vuông (JS `AVATAR_SIZE`, kẹp 16–size).
    pub avatar_size: u32,
    /// Khoảng lệch ô avatar (JS `OFFSET`, kẹp 0–(size-avatar_size)).
    pub offset: u32,
    /// Chất lượng WebP cho lần mã hóa đơn (1–100).
    pub quality: u8,
    /// Thang chất lượng thử dần cho `compose_static_sticker_profiles`.
    /// Rỗng → dùng `DEFAULT_QUALITIES`.
    pub qualities: Vec<u8>,
    /// Giới hạn byte đầu ra (mặc định `MAX_OUTPUT_BYTES`).
    pub max_output_bytes: usize,
}

impl Default for ComposeOptions {
    fn default() -> Self {
        Self {
            size: CANVAS_SIZE,
            avatar_size: AVATAR_SIZE,
            offset: OFFSET,
            quality: 92,
            qualities: DEFAULT_QUALITIES.to_vec(),
            max_output_bytes: MAX_OUTPUT_BYTES,
        }
    }
}

#[derive(Debug, Error)]
pub enum StickerCompositeError {
    /// Ảnh gốc rỗng, sai magic byte, hoặc decode thất bại (kèm lý do của
    /// decoder để router báo đúng lỗi cho người dùng).
    #[error("Ảnh gốc không đọc được: {0}")]
    InvalidSource(String),
    /// Khung rỗng, sai magic byte, hoặc decode thất bại.
    #[error("Khung sticker không đọc được: {0}")]
    InvalidFrame(String),
    /// File khung vượt 10 MB (JS: "Tệp khung Discord rỗng hoặc vượt giới
    /// hạn 10 MB.").
    #[error("Tệp khung Discord vượt giới hạn 10 MB ({0} byte).")]
    FrameTooLarge(usize),
    /// Không mức chất lượng nào nén xuống dưới giới hạn (kèm kích thước
    /// nhỏ nhất đã thử). Router fallback sang FFmpeg WebP như JS
    /// (`createStaticRust` trả null → `createWebp`).
    #[error(
        "Không thể nén sticker xuống dưới {max_bytes} byte (nhỏ nhất đã thử {smallest_bytes} byte)."
    )]
    OutputTooLarge {
        smallest_bytes: usize,
        max_bytes: usize,
    },
    /// Lỗi mã hóa WebP (hiếm — thường do ảnh rỗng sau khi ghép).
    #[error("Không mã hóa được sticker: {0}")]
    Encode(String),
}

fn load_image(buf: &[u8], what: &str) -> Result<DynamicImage, StickerCompositeError> {
    let err = |e: String| match what {
        "source" => StickerCompositeError::InvalidSource(e),
        _ => StickerCompositeError::InvalidFrame(e),
    };
    let decoded = ImageReader::new(Cursor::new(buf))
        .with_guessed_format()
        .map_err(|e| err(format!("không nhận diện được định dạng ảnh: {e}")))?
        .decode()
        .map_err(|e| err(format!("giải mã ảnh thất bại: {e}")))?;
    Ok(decoded)
}

fn encode_webp_bytes(image: &RgbaImage, quality: u8) -> Vec<u8> {
    let (width, height) = image.dimensions();
    webp::Encoder::from_rgba(image.as_raw(), width, height)
        .encode(quality.clamp(1, 100) as f32)
        .to_vec()
}

/// Ghép tĩnh: ảnh gốc COVER vào ô tròn + khung FIT đè lên (port y hệt
/// `render_static_composition` trong native/sticker-rs/src/lib.rs).
fn render_static_composition(
    source: &DynamicImage,
    overlay: &DynamicImage,
    size: u32,
    avatar_size: u32,
    requested_offset: u32,
) -> RgbaImage {
    let size = size.clamp(64, 512);
    let avatar_size = avatar_size.clamp(16, size);
    let max_offset = size.saturating_sub(avatar_size);
    let offset = requested_offset.min(max_offset);

    // Cắt ảnh người dùng thành vuông rồi bo tròn với viền khử răng cưa 1px
    // (giống hệt đường Canvas nhanh cũ).
    let avatar = source
        .resize_to_fill(avatar_size, avatar_size, FilterType::Lanczos3)
        .to_rgba8();
    let mut output = RgbaImage::new(size, size);
    let center = avatar_size as f32 / 2.0;
    let radius = center;

    for y in 0..avatar_size {
        for x in 0..avatar_size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge_alpha = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if edge_alpha <= 0.0 {
                continue;
            }

            let mut pixel = *avatar.get_pixel(x, y);
            pixel[3] = (pixel[3] as f32 * edge_alpha).round() as u8;
            output.put_pixel(offset + x, offset + y, pixel);
        }
    }

    // Giữ nguyên tỉ lệ khung + padding trong suốt (như đường FFmpeg).
    let (overlay_width, overlay_height) = overlay.dimensions();
    let scale = (size as f64 / overlay_width.max(1) as f64)
        .min(size as f64 / overlay_height.max(1) as f64);
    let fitted_width = ((overlay_width as f64 * scale).round() as u32).clamp(1, size);
    let fitted_height = ((overlay_height as f64 * scale).round() as u32).clamp(1, size);
    let fitted_overlay =
        imageops::resize(&overlay.to_rgba8(), fitted_width, fitted_height, FilterType::Lanczos3);
    let x = ((size - fitted_width) / 2) as i64;
    let y = ((size - fitted_height) / 2) as i64;
    imageops::overlay(&mut output, &fitted_overlay, x, y);
    output
}

/// Ghép 1 lần với 1 mức chất lượng WebP (port `compose_static_result`).
/// `source`: bytes ảnh người dùng (PNG/JPG/GIF/WebP tĩnh, từ reply hoặc
/// avatar Zalo). `frame`: bytes khung Discord PNG (từ GitHub raw, ≤10 MB).
pub fn compose_static_sticker(
    source: &[u8],
    frame: &[u8],
    opts: &ComposeOptions,
) -> Result<CompositedSticker, StickerCompositeError> {
    if source.is_empty() {
        return Err(StickerCompositeError::InvalidSource(
            "ảnh gốc rỗng".to_string(),
        ));
    }
    if frame.is_empty() {
        return Err(StickerCompositeError::InvalidFrame(
            "khung rỗng".to_string(),
        ));
    }
    if frame.len() > MAX_FRAME_BYTES {
        return Err(StickerCompositeError::FrameTooLarge(frame.len()));
    }
    let source_img = load_image(source, "source")?;
    let frame_img = load_image(frame, "frame")?;
    let size = opts.size.clamp(64, 512);
    let image = render_static_composition(
        &source_img,
        &frame_img,
        size,
        opts.avatar_size,
        opts.offset,
    );
    let bytes = encode_webp_bytes(&image, opts.quality);
    Ok(CompositedSticker {
        size: bytes.len(),
        bytes,
        format: StickerFormat::Webp,
        width: size,
        height: size,
        quality: opts.quality.clamp(1, 100),
        animated: false,
    })
}

/// Ghép 1 lần rồi thử thang chất lượng WebP giảm dần (port
/// `compose_static_profiles_result` + `createStaticRust` trong JS).
/// Mức đầu tiên ≤ `max_output_bytes` thì thắng; không mức nào vừa → lỗi
/// `OutputTooLarge` (router fallback sang FFmpeg WebP).
pub fn compose_static_sticker_profiles(
    source: &[u8],
    frame: &[u8],
    opts: &ComposeOptions,
) -> Result<CompositedSticker, StickerCompositeError> {
    if source.is_empty() {
        return Err(StickerCompositeError::InvalidSource(
            "ảnh gốc rỗng".to_string(),
        ));
    }
    if frame.is_empty() {
        return Err(StickerCompositeError::InvalidFrame(
            "khung rỗng".to_string(),
        ));
    }
    if frame.len() > MAX_FRAME_BYTES {
        return Err(StickerCompositeError::FrameTooLarge(frame.len()));
    }
    let source_img = load_image(source, "source")?;
    let frame_img = load_image(frame, "frame")?;
    let size = opts.size.clamp(64, 512);
    // Decode + ghép đúng 1 lần; chỉ lặp lại bước mã hóa WebP theo thang.
    let image = render_static_composition(
        &source_img,
        &frame_img,
        size,
        opts.avatar_size,
        opts.offset,
    );
    let qualities = if opts.qualities.is_empty() {
        DEFAULT_QUALITIES.to_vec()
    } else {
        opts.qualities.clone()
    };
    let mut smallest: Option<(Vec<u8>, u8)> = None;
    for quality in qualities {
        let quality = quality.clamp(1, 100);
        let encoded = encode_webp_bytes(&image, quality);
        if encoded.len() <= opts.max_output_bytes {
            return Ok(CompositedSticker {
                size: encoded.len(),
                bytes: encoded,
                format: StickerFormat::Webp,
                width: size,
                height: size,
                quality,
                animated: false,
            });
        }
        let is_smaller = smallest
            .as_ref()
            .map(|(current, _)| encoded.len() < current.len())
            .unwrap_or(true);
        if is_smaller {
            smallest = Some((encoded, quality));
        }
    }
    let (smallest_bytes, _) =
        smallest.ok_or_else(|| StickerCompositeError::Encode(
            "không mã hóa được mức chất lượng WebP nào".to_string(),
        ))?;
    Err(StickerCompositeError::OutputTooLarge {
        smallest_bytes: smallest_bytes.len(),
        max_bytes: opts.max_output_bytes,
    })
}

/// Biến thể tương thích FFmpeg (port `render_static_circle_composition`):
/// ghép toàn bộ ảnh + khung rồi mới áp mặt nạ tròn lên ảnh đã ghép xong
/// (khớp filter graph `buildFilterGraph` trong JS). Dùng khi router muốn
/// hành vi giống hệt đường FFmpeg cho ảnh tĩnh.
fn render_static_circle_composition(
    source: &DynamicImage,
    overlay: &DynamicImage,
    requested_size: u32,
) -> RgbaImage {
    let size = requested_size.clamp(64, 512);
    let mut output = source
        .resize_to_fill(size, size, FilterType::Lanczos3)
        .to_rgba8();
    let frame = imageops::resize(&overlay.to_rgba8(), size, size, FilterType::Lanczos3);
    imageops::overlay(&mut output, &frame, 0, 0);

    let center = size as f32 / 2.0;
    let radius = center;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge_alpha = (radius - distance).clamp(0.0, 1.0);
            let mut pixel = *output.get_pixel(x, y);
            pixel[3] = (pixel[3] as f32 * edge_alpha).round() as u8;
            output.put_pixel(x, y, pixel);
        }
    }
    output
}

pub fn compose_static_circle_sticker(
    source: &[u8],
    frame: &[u8],
    size: u32,
    quality: u8,
) -> Result<CompositedSticker, StickerCompositeError> {
    if source.is_empty() {
        return Err(StickerCompositeError::InvalidSource(
            "ảnh gốc rỗng".to_string(),
        ));
    }
    if frame.is_empty() {
        return Err(StickerCompositeError::InvalidFrame(
            "khung rỗng".to_string(),
        ));
    }
    if frame.len() > MAX_FRAME_BYTES {
        return Err(StickerCompositeError::FrameTooLarge(frame.len()));
    }
    let source_img = load_image(source, "source")?;
    let frame_img = load_image(frame, "frame")?;
    let size = size.clamp(64, 512);
    let image = render_static_circle_composition(&source_img, &frame_img, size);
    let bytes = encode_webp_bytes(&image, quality);
    Ok(CompositedSticker {
        size: bytes.len(),
        bytes,
        format: StickerFormat::Webp,
        width: size,
        height: size,
        quality: quality.clamp(1, 100),
        animated: false,
    })
}

/// Ảnh có động không (port `isAnimatedBuffer` trong
/// core/stkDiscordService.js). Router dùng để chọn đường tĩnh (file này)
/// hay đường FFmpeg: nguồn/khung động (GIF nhiều khung, APNG, WebP động,
/// video) KHÔNG đi đường tĩnh. `extension` là đuôi file nguồn (".gif",
/// ".mp4", ...) nếu biết, rỗng nếu chỉ có bytes.
pub fn is_animated_buffer(buf: &[u8], extension: &str) -> bool {
    if buf.len() < 16 {
        return false;
    }
    let ext = extension.to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        ".mp4" | ".m4v" | ".mov" | ".webm" | ".mkv"
    ) {
        return true;
    }
    // GIF: đếm dấu phân tách khung (0x2C); >1 khung → động.
    if ext == ".gif" || buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a") {
        let mut frames = 0;
        for i in 13..buf.len() {
            if buf[i] == 0x2c {
                frames += 1;
                if frames > 1 {
                    return true;
                }
            }
        }
        return false;
    }
    // APNG: chunk acTL.
    if ext == ".png" || (buf[0] == 0x89 && &buf[1..4] == b"PNG") {
        return find_subslice(buf, b"acTL").is_some();
    }
    // WebP động: chunk ANIM hoặc ANMF.
    if ext == ".webp"
        || (&buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP")
    {
        return find_subslice(buf, b"ANIM").is_some()
            || find_subslice(buf, b"ANMF").is_some();
    }
    false
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Kiểm tra magic byte (port `isValidImageBuffer` trong
/// core/stkDiscordService.js). Dùng để kiểm tra khung vừa tải về trước
/// khi ghép (JS kiểm tra sau `ensureRemoteAsset`).
pub fn is_valid_image_buffer(buf: &[u8], file_name: &str) -> bool {
    if buf.len() < 12 {
        return false;
    }
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => buf[..8] == [137, 80, 78, 71, 13, 10, 26, 10],
        "jpg" | "jpeg" => buf[0] == 0xff && buf[1] == 0xd8 && buf[2] == 0xff,
        "gif" => &buf[..6] == b"GIF87a" || &buf[..6] == b"GIF89a",
        "webp" => &buf[..4] == b"RIFF" && &buf[8..12] == b"WEBP",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    /// Mã hóa ảnh test thành PNG bytes (như test trong native/sticker-rs).
    fn png_bytes(image: &DynamicImage) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        image.write_to(&mut cursor, ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    fn solid_rgba(w: u32, h: u32, px: Rgba<u8>) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, px))
    }

    /// Ảnh "giống ảnh thật": nhiễu giả ngẫu nhiên xác định (WebP lossy nén
    /// kém hơn ảnh phẳng, dùng để thử thang chất lượng).
    fn noisy_image(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let r = ((x * 7 + y * 13) % 256) as u8;
            let g = ((x * 11 + y * 5) % 256) as u8;
            let b = ((x * 3 + y * 17) % 256) as u8;
            *px = Rgba([r, g, b, 255]);
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn static_composition_keeps_transparent_corners_and_center_avatar() {
        // Port test native: avatar đỏ 32x32, khung trong suốt, canvas 64.
        let avatar = solid_rgba(32, 32, Rgba([240, 30, 20, 255]));
        let overlay = DynamicImage::ImageRgba8(RgbaImage::new(32, 32));
        let result = render_static_composition(&avatar, &overlay, 64, 52, 6);

        assert_eq!(result.dimensions(), (64, 64));
        assert_eq!(result.get_pixel(0, 0)[3], 0);
        assert!(result.get_pixel(32, 32)[3] > 240);
        assert!(result.get_pixel(32, 32)[0] > 200);
    }

    #[test]
    fn compose_static_emits_valid_webp() {
        let source = png_bytes(&solid_rgba(32, 32, Rgba([10, 200, 30, 255])));
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(32, 32)));
        let out = compose_static_sticker(&source, &frame, &ComposeOptions::default())
            .expect("ghép tĩnh phải thành công");
        assert_eq!(&out.bytes[0..4], b"RIFF");
        assert_eq!(&out.bytes[8..12], b"WEBP");
        assert_eq!((out.width, out.height), (CANVAS_SIZE, CANVAS_SIZE));
        assert_eq!(out.format, StickerFormat::Webp);
        assert_eq!(out.content_type(), "image/webp");
        assert!(!out.animated);
        assert!(out.size <= MAX_OUTPUT_BYTES);
        assert_eq!(out.size, out.bytes.len());
    }

    #[test]
    fn profiles_ladder_picks_first_fitting_quality() {
        let source = png_bytes(&noisy_image(288, 288));
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(288, 288)));
        let out = compose_static_sticker_profiles(&source, &frame, &ComposeOptions::default())
            .expect("ảnh nhiễu 288x288 ở q92 vẫn dưới 480 KiB");
        // Mức đầu tiên của thang phải thắng khi vừa giới hạn.
        assert_eq!(out.quality, 92);
        assert!(out.size <= MAX_OUTPUT_BYTES);
    }

    #[test]
    fn profiles_returns_output_too_large_when_nothing_fits() {
        let source = png_bytes(&noisy_image(288, 288));
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(288, 288)));
        let mut opts = ComposeOptions::default();
        opts.max_output_bytes = 100; // Không mức nào nén được xuống 100 byte.
        let err = compose_static_sticker_profiles(&source, &frame, &opts)
            .expect_err("giới hạn 100 byte phải trả lỗi OutputTooLarge");
        match err {
            StickerCompositeError::OutputTooLarge {
                smallest_bytes,
                max_bytes,
            } => {
                assert!(smallest_bytes > 100);
                assert_eq!(max_bytes, 100);
            }
            other => panic!("sai loại lỗi: {other}"),
        }
    }

    #[test]
    fn invalid_source_returns_clear_error() {
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(32, 32)));
        let err = compose_static_sticker(b"day-khong-phai-anh", &frame, &ComposeOptions::default())
            .expect_err("ảnh gốc rác phải lỗi");
        assert!(matches!(err, StickerCompositeError::InvalidSource(_)));
        assert!(err.to_string().contains("Ảnh gốc"));
    }

    #[test]
    fn invalid_frame_returns_clear_error() {
        let source = png_bytes(&solid_rgba(32, 32, Rgba([10, 200, 30, 255])));
        let err = compose_static_sticker(&source, b"khung-hong", &ComposeOptions::default())
            .expect_err("khung rác phải lỗi");
        assert!(matches!(err, StickerCompositeError::InvalidFrame(_)));
        assert!(err.to_string().contains("Khung"));
    }

    #[test]
    fn empty_inputs_return_clear_errors() {
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(32, 32)));
        assert!(matches!(
            compose_static_sticker(&[], &frame, &ComposeOptions::default()),
            Err(StickerCompositeError::InvalidSource(_))
        ));
        let source = png_bytes(&solid_rgba(32, 32, Rgba([10, 200, 30, 255])));
        assert!(matches!(
            compose_static_sticker(&source, &[], &ComposeOptions::default()),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
    }

    #[test]
    fn frame_too_large_returns_error_before_decode() {
        let source = png_bytes(&solid_rgba(32, 32, Rgba([10, 200, 30, 255])));
        let big_frame = vec![0u8; MAX_FRAME_BYTES + 1];
        let err = compose_static_sticker(&source, &big_frame, &ComposeOptions::default())
            .expect_err("khung >10 MB phải lỗi FrameTooLarge");
        match err {
            StickerCompositeError::FrameTooLarge(n) => {
                assert_eq!(n, MAX_FRAME_BYTES + 1);
            }
            other => panic!("sai loại lỗi: {other}"),
        }
    }

    #[test]
    fn circle_variant_clips_composite_and_keeps_center_visible() {
        // Port test native: khung xanh mờ đè lên avatar đỏ, mặt nạ tròn sau.
        let source = solid_rgba(32, 32, Rgba([240, 30, 20, 255]));
        let overlay = solid_rgba(32, 32, Rgba([20, 40, 240, 128]));
        let result = render_static_circle_composition(&source, &overlay, 64);
        assert_eq!(result.dimensions(), (64, 64));
        assert_eq!(result.get_pixel(0, 0)[3], 0);
        let center = result.get_pixel(32, 32);
        assert!(center[3] > 240);
        assert!(
            center[0] > 80 && center[2] > 80,
            "khung phải được ghép trước khi áp mặt nạ tròn"
        );
    }

    #[test]
    fn circle_variant_emits_valid_webp() {
        let source = png_bytes(&solid_rgba(32, 32, Rgba([240, 30, 20, 255])));
        let frame = png_bytes(&DynamicImage::ImageRgba8(RgbaImage::new(32, 32)));
        let out = compose_static_circle_sticker(&source, &frame, 64, 68)
            .expect("biến thể tròn phải mã hóa được");
        assert_eq!(&out.bytes[0..4], b"RIFF");
        assert_eq!(&out.bytes[8..12], b"WEBP");
        assert_eq!((out.width, out.height), (64, 64));
    }

    #[test]
    fn animated_detection_matches_js_rules() {
        // GIF 1 khung (chỉ 1 dấu 0x2C sau header 13 byte) → tĩnh.
        let mut gif1 = b"GIF89a".to_vec();
        gif1.extend_from_slice(&[0u8; 7]);
        gif1.push(0x2c);
        gif1.extend_from_slice(&[0u8; 10]);
        assert!(!is_animated_buffer(&gif1, ".gif"));

        // GIF 2 khung → động.
        let mut gif2 = gif1.clone();
        gif2.push(0x2c);
        assert!(is_animated_buffer(&gif2, ".gif"));

        // PNG có chunk acTL → APNG → động; PNG thường → tĩnh.
        let mut apng = vec![0x89, b'P', b'N', b'G', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        apng.extend_from_slice(b"acTL");
        assert!(is_animated_buffer(&apng, ".png"));
        let png = vec![0x89, b'P', b'N', b'G', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!is_animated_buffer(&png, ".png"));

        // WebP có chunk ANIM → động; không có → tĩnh.
        let mut webp_anim = b"RIFF".to_vec();
        webp_anim.extend_from_slice(&[0u8; 4]);
        webp_anim.extend_from_slice(b"WEBP");
        webp_anim.extend_from_slice(b"ANIM");
        assert!(is_animated_buffer(&webp_anim, ".webp"));
        let webp_still = b"RIFF\x00\x00\x00\x00WEBP".to_vec();
        assert!(!is_animated_buffer(&webp_still, ".webp"));

        // Video theo đuôi file → động.
        let buf = vec![0u8; 32];
        assert!(is_animated_buffer(&buf, ".mp4"));
        assert!(!is_animated_buffer(&buf, ".png"));
        // Buffer quá ngắn → tĩnh.
        assert!(!is_animated_buffer(b"GIF89a", ".gif"));
    }

    #[test]
    fn valid_image_buffer_checks_magic_bytes() {
        assert!(is_valid_image_buffer(
            &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 0],
            "1_a_x.png"
        ));
        assert!(is_valid_image_buffer(
            &[0xff, 0xd8, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            "a.jpg"
        ));
        assert!(is_valid_image_buffer(b"GIF89a123456", "a.gif"));
        assert!(is_valid_image_buffer(
            b"RIFF\x00\x00\x00\x00WEBP",
            "a.webp"
        ));
        assert!(!is_valid_image_buffer(b"khong-phai-anh!", "a.png"));
        assert!(!is_valid_image_buffer(&[137, 80, 78, 71], "a.png")); // <12 byte
        assert!(!is_valid_image_buffer(
            &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 0],
            "a.bin"
        ));
    }
}
