// Ghép ảnh người dùng + khung Discord thành sticker — bước ProcessStk của
// lệnh /stk (port `core/stkDiscordService.js` + `native/sticker-rs/src/lib.rs`,
// bỏ phần napi; chỉ ghép ảnh, KHÔNG gọi API Zalo).
//
// Luồng JS (core/stkDiscordService.js `processDiscordSticker`):
//   1. Resolve nguồn media: URL ảnh/sticker/GIF/video được reply, nếu không
//      reply media thì dùng avatar Zalo của người gửi lệnh (router làm bước
//      này, dùng `commands::autocmds::stk_frame_url` để lấy URL khung).
//   2. Tải khung từ GitHub raw (DEVTRAN07/Discord-decor, 200 khung trong
//      `core/data/stkDiscord200.json`), tối đa 10 MB.
//   3. Nguồn tĩnh (PNG/JPG) + khung tĩnh (PNG) → đường nhanh tĩnh (file này):
//      ghép 1 khung 288x288 rồi mã hóa WebP. Nguồn/khung động (GIF/APNG/WebP
//      động/video) hoặc đường tĩnh nén không xuống dưới giới hạn → đường
//      FFmpeg `compose_via_ffmpeg` (port `createWebp` trong JS, thang
//      profile giảm dần 288→160px).
//   4. Router upload ảnh đã ghép qua `zalo::upload_sticker_image`, lấy
//      CDN URL bằng `pick_sticker_cdn_url` (kèm `fileUrl` fallback như
//      JS), rồi gửi bằng
//      `send_custom_sticker_url(build_sticker_url(cdn, format == webp))`.
//      Response upload có thể mang `data` mã hóa AES — parser trong
//      `zalo::client` giải mã trước khi lấy URL (như upstream
//      `parse_upload_response`); không giải mã thì mất URL oan.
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
    /// Lỗi đường FFmpeg (port `createWebp` trong JS): ghép/nén bằng
    /// FFmpeg thất bại (thiếu binary, lỗi filter, timeout).
    #[error("Không ghép được khung bằng FFmpeg: {0}")]
    Ffmpeg(String),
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

// ===========================================================================
// Đường FFmpeg (port `createWebp` + `buildFilterGraph` trong
// core/stkDiscordService.js) — dùng khi nguồn/khung động (GIF/WebP động/
// video) hoặc đường tĩnh nén không xuống dưới giới hạn. JS dùng đường
// này cho mọi nguồn không đi được đường tĩnh nhanh; bản Rust trước đây
// không có fallback nên reply video/GIF động là lỗi "Ảnh gốc không đọc
// được" — đó là 1 nhánh của /stk "không tạo được khung".
// ===========================================================================

/// Số luồng FFmpeg (JS `mediaResourceLimits.FFMPEG_THREADS`: 1–4 theo
/// CPU; mặc định 2, override bằng env JT_FFMPEG_THREADS).
pub fn ffmpeg_threads() -> u32 {
    std::env::var("JT_FFMPEG_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| (1..=4).contains(n))
        .unwrap_or(2)
}

/// Đường dẫn binary FFmpeg (env FFMPEG_PATH, mặc định `ffmpeg`).
pub fn ffmpeg_path() -> String {
    std::env::var("FFMPEG_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "ffmpeg".to_string())
}

/// Đoán đuôi file nguồn (port `sourceExtension` trong
/// core/stickerService.js): magic byte trước, rồi content-type, rồi
/// đuôi URL; không nhận diện được → ".bin" (JS từ chối nguồn này).
pub fn source_extension(url: &str, content_type: &str, buf: &[u8]) -> &'static str {
    if buf.len() >= 6 && (&buf[..6] == b"GIF87a" || &buf[..6] == b"GIF89a") {
        return ".gif";
    }
    if buf.len() >= 4 && buf[0] == 0x89 && &buf[1..4] == b"PNG" {
        return ".png";
    }
    if buf.len() >= 12 && &buf[..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        return ".webp";
    }
    if buf.len() >= 3 && buf[0] == 0xff && buf[1] == 0xd8 && buf[2] == 0xff {
        return ".jpg";
    }
    if buf.len() > 8 && &buf[4..8] == b"ftyp" {
        return ".mp4";
    }
    if buf.len() >= 4 && &buf[..4] == b"\x1a\x45\xdf\xa3" {
        return ".webm";
    }
    let ty = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match ty.as_str() {
        "image/png" => return ".png",
        "image/jpeg" => return ".jpg",
        "image/gif" => return ".gif",
        "image/webp" => return ".webp",
        "video/mp4" => return ".mp4",
        "video/webm" => return ".webm",
        "video/quicktime" => return ".mov",
        _ => {}
    }
    let path = url.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => ".png",
        "jpg" | "jpeg" => ".jpg",
        "gif" => ".gif",
        "webp" => ".webp",
        "mp4" => ".mp4",
        "webm" => ".webm",
        "mov" | "m4v" => ".mov",
        _ => ".bin",
    }
}

/// 1 mức thử của thang FFmpeg (port `profiles` trong `createWebp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfmpegProfile {
    /// Kích thước canvas vuông của mức này.
    pub size: u32,
    /// Số khung/giây.
    pub fps: u32,
    /// Chất lượng libwebp (0–100).
    pub quality: u8,
    /// Thời lượng tối đa (giây) khi xuất động.
    pub duration: u64,
    /// Chỉ lấy khung đầu (mức cuối cho nguồn động).
    pub first_frame_only: bool,
}

/// Thang thử FFmpeg (port y hệt JS): nguồn động 4 mức 288→160px,
/// nguồn tĩnh 4 mức 288→160px; mức cuối cho động chỉ lấy 1 khung
/// để luôn có kết quả dùng được.
pub fn ffmpeg_profiles(animated: bool) -> Vec<FfmpegProfile> {
    if animated {
        vec![
            FfmpegProfile {
                size: 288,
                fps: 10,
                quality: 38,
                duration: 5,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 256,
                fps: 7,
                quality: 26,
                duration: 5,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 224,
                fps: 5,
                quality: 18,
                duration: 3,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 160,
                fps: 1,
                quality: 5,
                duration: 1,
                first_frame_only: true,
            },
        ]
    } else {
        vec![
            FfmpegProfile {
                size: 288,
                fps: 1,
                quality: 38,
                duration: 1,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 256,
                fps: 1,
                quality: 24,
                duration: 1,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 192,
                fps: 1,
                quality: 10,
                duration: 1,
                first_frame_only: false,
            },
            FfmpegProfile {
                size: 160,
                fps: 1,
                quality: 5,
                duration: 1,
                first_frame_only: false,
            },
        ]
    }
}

/// Số thành float theo cách JS in số (nguyên thì không có ".0") — dùng
/// cho mặt nạ tròn trong filter graph để chuỗi khớp y hệt JS.
fn js_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Dựng filter graph FFmpeg (port `buildFilterGraph` trong
/// core/stkDiscordService.js): avatar scale COVER + cắt vuông, khung
/// scale FIT + padding trong suốt, ghép lên nền đen, cắt tròn bằng mặt
/// nạ (hợp của hình tròn avatar và alpha của khung), xuất yuva420p.
/// Hàm thuần để test được chuỗi filter mà không cần chạy FFmpeg.
pub fn build_ffmpeg_filter_graph(fps: u32, canvas_size: u32) -> String {
    // JS: outputSize = max(160, min(288, round(canvas/2)*2)).
    let rounded = ((canvas_size as f64) / 2.0).round() as u32 * 2;
    let output_size = rounded.min(CANVAS_SIZE).max(160);
    let scale = output_size as f64 / CANVAS_SIZE as f64;
    // JS: avatarSize = max(128, round(AVATAR_SIZE*scale/2)*2).
    let avatar_size = (128).max(((AVATAR_SIZE as f64 * scale) / 2.0).round() as u32 * 2);
    let offset = (output_size - avatar_size) / 2;
    let center = offset as f64 + avatar_size as f64 / 2.0;
    let circle_mask = format!(
        "255*max(0\\,min(1\\,{}-hypot(X-{}\\,Y-{})))",
        js_num(avatar_size as f64 / 2.0),
        js_num(center),
        js_num(center)
    );
    [
        format!(
            "[0:v]scale={avatar_size}:{avatar_size}:force_original_aspect_ratio=increase:flags=lanczos,crop={avatar_size}:{avatar_size},setsar=1,format=rgba[avatar]"
        ),
        format!(
            "[1:v]scale={output_size}:{output_size}:force_original_aspect_ratio=decrease:flags=lanczos,pad={output_size}:{output_size}:(ow-iw)/2:(oh-ih)/2:color=black@0,setsar=1,format=rgba,split=2[decorColor][decorAlphaSource]"
        ),
        format!("[2:v]scale={output_size}:{output_size},format=rgb24[base]"),
        format!("[base][avatar]overlay={offset}:{offset}:format=auto[stage]"),
        format!("[stage][decorColor]overlay=0:0:format=auto,format=rgb24,fps={fps}[rgb]"),
        format!(
            "nullsrc=s={output_size}x{output_size}:r={fps},format=gray,geq=lum='{circle_mask}'[circle]"
        ),
        "[decorAlphaSource]alphaextract,format=gray[decorAlpha]".to_string(),
        "[circle][decorAlpha]blend=all_mode=lighten[mask]".to_string(),
        "[rgb][mask]alphamerge,format=yuva420p[out]".to_string(),
    ]
    .join(";")
}

/// Tham số input cho 1 file vào FFmpeg (port `inputArgs` trong JS):
/// ảnh tĩnh không động → loop 1 ảnh với framerate; còn lại (GIF/WebP
/// động/video) → lặp vô hạn.
fn ffmpeg_input_args(path: &str, extension: &str, animated: bool, fps: u32) -> Vec<String> {
    let ext = extension.to_ascii_lowercase();
    if !animated && matches!(ext.as_str(), ".png" | ".jpg" | ".jpeg") {
        vec![
            "-loop".to_string(),
            "1".to_string(),
            "-framerate".to_string(),
            fps.to_string(),
            "-i".to_string(),
            path.to_string(),
        ]
    } else {
        vec!["-stream_loop".to_string(), "-1".to_string(), "-i".to_string(), path.to_string()]
    }
}

/// Chạy 1 lệnh FFmpeg với timeout (ms): hết giờ thì kill tiến trình.
/// Đồng bộ — caller chạy trong `spawn_blocking`.
fn run_ffmpeg_timeout(args: &[String], timeout_ms: u64) -> Result<(), String> {
    use std::process::Command;
    use std::time::{Duration, Instant};
    // Dùng spawn + poll để có timeout thật (Command::output không timeout).
    let mut child = Command::new(ffmpeg_path())
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "không tìm thấy binary ffmpeg (cài ffmpeg hoặc đặt FFMPEG_PATH)".to_string()
            } else {
                format!("không chạy được ffmpeg: {e}")
            }
        })?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut stderr = String::new();
                if let Some(mut err) = child.stderr.take() {
                    use std::io::Read;
                    let _ = err.read_to_string(&mut stderr);
                }
                let tail: String = stderr.chars().rev().take(500).collect::<String>().chars().rev().collect();
                return Err(format!(
                    "ffmpeg thoát mã {}: {}",
                    status.code().unwrap_or(-1),
                    tail.trim()
                ));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("ffmpeg quá thời gian {timeout_ms}ms"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("lỗi chờ ffmpeg: {e}")),
        }
    }
}

/// Ghép bằng FFmpeg (port `createWebp` trong JS): thử thang profile
/// giảm dần (kích thước/fps/chất lượng/thời lượng) cho tới khi file
/// WebP ≤ `MAX_OUTPUT_BYTES`; mức nào cũng quá lớn → lỗi
/// `OutputTooLarge`. `source_path`/`frame_path` là file tạm router đã
/// ghi sẵn (nguồn + khung). Tổng ngân sách 45s như JS, mỗi lần thử
/// tối đa 10s. Đồng bộ — caller chạy trong `spawn_blocking`.
pub fn compose_via_ffmpeg(
    source_path: &std::path::Path,
    source_ext: &str,
    source_animated: bool,
    frame_path: &std::path::Path,
    frame_animated: bool,
) -> Result<CompositedSticker, StickerCompositeError> {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    let animated = source_animated || frame_animated;
    let threads = ffmpeg_threads().to_string();
    let total_budget = Duration::from_secs(45);
    let started = Instant::now();
    let mut last_error = "không thử được mức FFmpeg nào".to_string();
    let mut attempts: Vec<String> = Vec::new();
    let mut smallest: Option<usize> = None;
    for profile in ffmpeg_profiles(animated) {
        let remaining = total_budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            last_error = "hết thời gian tối đa khi nén sticker".to_string();
            break;
        }
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let output_path = std::env::temp_dir().join(format!(
            "jt-stk-ffmpeg-{}-{}.webp",
            std::process::id(),
            ts
        ));
        let output_path_str = output_path.to_string_lossy().to_string();
        let output_animated = animated && !profile.first_frame_only;
        let filter = build_ffmpeg_filter_graph(profile.fps, profile.size);
        let frame_ext = frame_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_else(|| ".png".to_string());
        let mut args: Vec<String> = vec![
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-y".to_string(),
        ];
        args.extend(ffmpeg_input_args(
            &source_path.to_string_lossy(),
            source_ext,
            source_animated,
            profile.fps,
        ));
        args.extend(ffmpeg_input_args(
            &frame_path.to_string_lossy(),
            &frame_ext,
            frame_animated,
            profile.fps,
        ));
        args.extend([
            "-f".to_string(),
            "lavfi".to_string(),
            "-i".to_string(),
            format!("color=c=black:s={}x{}:r={}", profile.size, profile.size, profile.fps),
            "-filter_complex_threads".to_string(),
            threads.clone(),
            "-filter_complex".to_string(),
            filter,
            "-map".to_string(),
            "[out]".to_string(),
            "-an".to_string(),
        ]);
        if output_animated {
            args.push("-t".to_string());
            args.push(profile.duration.to_string());
        } else {
            args.push("-frames:v".to_string());
            args.push("1".to_string());
        }
        args.extend([
            "-c:v".to_string(),
            "libwebp".to_string(),
            "-lossless".to_string(),
            "0".to_string(),
            "-q:v".to_string(),
            profile.quality.to_string(),
            "-compression_level".to_string(),
            "6".to_string(),
            "-preset".to_string(),
            "picture".to_string(),
            "-threads".to_string(),
            threads.clone(),
            "-pix_fmt".to_string(),
            "bgra".to_string(),
            "-loop".to_string(),
            "0".to_string(),
            output_path_str.clone(),
        ]);
        let attempt_timeout = remaining.min(Duration::from_secs(10)).as_millis() as u64;
        match run_ffmpeg_timeout(&args, attempt_timeout) {
            Ok(()) => match std::fs::read(&output_path) {
                Ok(bytes) => {
                    let size = bytes.len();
                    attempts.push(format!(
                        "{}px/{}fps/{}q={}KB",
                        profile.size,
                        profile.fps,
                        profile.quality,
                        size / 1024
                    ));
                    smallest = Some(smallest.map_or(size, |m: usize| m.min(size)));
                    let _ = std::fs::remove_file(&output_path);
                    if size > 0 && size <= MAX_OUTPUT_BYTES {
                        return Ok(CompositedSticker {
                            size,
                            bytes,
                            format: StickerFormat::Webp,
                            width: profile.size,
                            height: profile.size,
                            quality: profile.quality,
                            animated: output_animated,
                        });
                    }
                    last_error = "sticker sau nén vẫn vượt giới hạn 512 KB".to_string();
                }
                Err(e) => {
                    last_error = format!("không đọc được file WebP FFmpeg vừa tạo: {e}");
                }
            },
            Err(e) => {
                let _ = std::fs::remove_file(&output_path);
                last_error = format!("không thể ghép/nén khung Discord bằng FFmpeg: {e}");
            }
        }
    }
    if attempts.is_empty() {
        Err(StickerCompositeError::Ffmpeg(last_error))
    } else {
        Err(StickerCompositeError::OutputTooLarge {
            smallest_bytes: smallest.unwrap_or(MAX_OUTPUT_BYTES + 1),
            max_bytes: MAX_OUTPUT_BYTES,
        })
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
    fn source_extension_prefers_magic_bytes_then_type_then_url() {
        // Magic byte thắng content-type/URL.
        assert_eq!(
            source_extension(
                "https://x/a.jpg",
                "image/png",
                &[0x89, b'P', b'N', b'G', 0, 0, 0, 0]
            ),
            ".png"
        );
        assert_eq!(
            source_extension("https://x/a.png", "", &[0xff, 0xd8, 0xff, 0, 0]),
            ".jpg"
        );
        assert_eq!(source_extension("", "", b"GIF89a123456"), ".gif");
        assert_eq!(
            source_extension("", "", b"RIFF\x00\x00\x00\x00WEBP"),
            ".webp"
        );
        // Không có magic thì content-type, rồi đuôi URL.
        assert_eq!(
            source_extension("https://x/a.bin", "video/mp4", &[1, 2, 3]),
            ".mp4"
        );
        assert_eq!(
            source_extension("https://x/a.mov?x=1", "", &[1, 2, 3]),
            ".mov"
        );
        assert_eq!(source_extension("https://x/a.jpeg", "", &[1, 2, 3]), ".jpg");
        // Không nhận diện được -> .bin (JS từ chối nguồn này).
        assert_eq!(source_extension("https://x/a", "", &[1, 2, 3]), ".bin");
    }

    #[test]
    fn ffmpeg_filter_graph_matches_js_geometry() {
        // Canvas 288/fps 10: avatar 240, offset 24, tâm 144, bán kính 120.
        let g = build_ffmpeg_filter_graph(10, 288);
        assert!(g.contains("[0:v]scale=240:240:force_original_aspect_ratio=increase:flags=lanczos,crop=240:240,setsar=1,format=rgba[avatar]"));
        assert!(g.contains("[base][avatar]overlay=24:24:format=auto[stage]"));
        assert!(g.contains("nullsrc=s=288x288:r=10,format=gray,geq=lum='255*max(0\\,min(1\\,120-hypot(X-144\\,Y-144)))'[circle]"));
        assert!(g.contains("[rgb][mask]alphamerge,format=yuva420p[out]"));
        assert!(g.contains("fps=10[rgb]"));
        // Canvas nhỏ hơn thì co theo (256 -> avatar 214).
        let g2 = build_ffmpeg_filter_graph(7, 256);
        assert!(g2.contains("nullsrc=s=256x256:r=7"));
        assert!(g2.contains("[0:v]scale=214:214"));
    }

    #[test]
    fn ffmpeg_profiles_ladder_matches_js() {
        let anim = ffmpeg_profiles(true);
        assert_eq!(anim.len(), 4);
        assert_eq!((anim[0].size, anim[0].fps, anim[0].quality, anim[0].duration), (288, 10, 38, 5));
        assert!(!anim[0].first_frame_only);
        assert!(anim[3].first_frame_only);
        assert_eq!((anim[3].size, anim[3].fps, anim[3].quality), (160, 1, 5));
        let stat = ffmpeg_profiles(false);
        assert_eq!(stat.len(), 4);
        assert_eq!((stat[0].size, stat[0].fps, stat[0].quality), (288, 1, 38));
        assert_eq!((stat[2].size, stat[2].fps, stat[2].quality), (192, 1, 10));
        assert!(!stat.iter().any(|p| p.first_frame_only));
    }

    /// Có ffmpeg không (test tích hợp bỏ qua khi thiếu binary).
    fn ffmpeg_available() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn write_temp_png(path: &std::path::Path, px: Rgba<u8>) {
        let img = solid_rgba(64, 64, px);
        std::fs::write(path, png_bytes(&img)).unwrap();
    }

    #[test]
    fn ffmpeg_compose_static_png_matches_static_path() {
        if !ffmpeg_available() {
            eprintln!("bỏ qua test FFmpeg: thiếu binary ffmpeg");
            return;
        }
        let dir = std::env::temp_dir();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let src = dir.join(format!("jt-test-ffmpeg-src-{ts}.png"));
        let frame = dir.join(format!("jt-test-ffmpeg-frame-{ts}.png"));
        write_temp_png(&src, Rgba([10, 200, 30, 255]));
        write_temp_png(&frame, Rgba([0, 0, 0, 0]));
        let out = compose_via_ffmpeg(&src, ".png", false, &frame, false);
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&frame);
        let out = out.expect("FFmpeg phải ghép được 2 ảnh PNG tĩnh");
        assert_eq!(&out.bytes[0..4], b"RIFF");
        assert_eq!(&out.bytes[8..12], b"WEBP");
        assert_eq!((out.width, out.height), (288, 288));
        assert!(out.size <= MAX_OUTPUT_BYTES);
        assert!(!out.animated);
    }

    #[test]
    fn ffmpeg_compose_video_source_produces_webp() {
        if !ffmpeg_available() {
            eprintln!("bỏ qua test FFmpeg: thiếu binary ffmpeg");
            return;
        }
        // Tạo video mp4 1s bằng chính ffmpeg (nguồn video reply thật).
        let dir = std::env::temp_dir();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let src = dir.join(format!("jt-test-ffmpeg-vid-{ts}.mp4"));
        let frame = dir.join(format!("jt-test-ffmpeg-vframe-{ts}.png"));
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-loglevel", "error",
                "-f", "lavfi", "-i", "color=c=red:s=64x64:d=1",
                "-c:v", "libx264", "-pix_fmt", "yuv420p",
            ])
            .arg(&src)
            .status();
        let Ok(status) = status else {
            eprintln!("bỏ qua test video: không chạy được ffmpeg");
            return;
        };
        if !status.success() {
            eprintln!("bỏ qua test video: không tạo được mp4 mẫu");
            return;
        }
        write_temp_png(&frame, Rgba([0, 0, 0, 0]));
        let out = compose_via_ffmpeg(&src, ".mp4", true, &frame, false);
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&frame);
        let out = out.expect("FFmpeg phải ghép được nguồn video mp4");
        assert_eq!(&out.bytes[0..4], b"RIFF");
        assert_eq!(&out.bytes[8..12], b"WEBP");
        assert_eq!((out.width, out.height), (288, 288));
        assert!(out.size <= MAX_OUTPUT_BYTES);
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
