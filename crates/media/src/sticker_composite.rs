// Ghép ảnh người dùng + khung Discord APNG thành sticker WebP động.
//
// Viết lại GỌN theo code Python gốc của user
// (`~/workspace/jt-stk-python/stk_original.py`: `get_decor_frames` +
// `process_discord_decor`), KHÔNG theo JS cũ (lỗi đầy). Pipeline y hệt
// Python:
//
//   1. Decode ĐỦ frame của khung APNG (`image` crate `ApngDecoder` trả
//      full frame đã composite theo dispose/blend), sample còn ≤45
//      frame, duration 35–65ms/frame (15–25 FPS), cache 50 khung.
//   2. Decode nguồn (PNG/JPG/GIF/APNG/WebP; GIF/APNG/WebP động lấy đủ
//      frame; video → ffmpeg trích nhiều frame trải đều theo thời
//      lượng, khớp số frame khung (tối đa 45); lỗi thì fallback 1
//      frame ở 0.5s như Python).
//   3. Avatar: crop vuông giữa → resize 240 → cắt TRÒN (nhân alpha với
//      mask ellipse). Nguồn động thì cắt tròn từng frame.
//   4. Ghép từng frame khung lên frame avatar (avatar quay vòng) trên
//      canvas 288x288 NỀN TRONG SUỐT (RGBA 0,0,0,0), avatar ở (24,24).
//   5. Encode WebP động (`webp::AnimEncoder`, quality 45, loop 0).
//      Số frame output được ĐẾM từ chunk ANMF trong bytes thật, không
//      tin cờ tính sẵn.
//
// Chỉ dùng FFmpeg cho nguồn video (trích nhiều frame; fallback 1
// frame ở 0.5s). Encode WebP động thuần Rust, không qua FFmpeg. Không có thang profile/thang chất
// lượng nhiều mức như JS — chỉ thử lại quality 45 → 30 và hạ nửa số
// frame khi output vượt giới hạn 480 KiB của Zalo.

use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, Delay, DynamicImage, ImageReader, RgbaImage};
use rand::Rng;
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// Kích thước canvas đầu ra (Python `CANVAS_SIZE`).
pub const CANVAS_SIZE: u32 = 288;
/// Kích thước ô avatar vuông (Python `AVATAR_SIZE`).
pub const AVATAR_SIZE: u32 = 240;
/// Khoảng lệch của ô avatar so với góc canvas (Python `OFFSET`).
pub const OFFSET: u32 = 24;
/// Giới hạn byte đầu ra (480 KiB, thấp hơn giới hạn vận chuyển 512 KiB
/// của Zalo 32 KiB).
pub const MAX_OUTPUT_BYTES: usize = 480 * 1024;
/// Giới hạn byte file khung (Python không giới hạn, giữ mức cũ 10 MB).
pub const MAX_FRAME_BYTES: usize = 10 * 1024 * 1024;
/// Chất lượng WebP (Python `quality=45`).
pub const WEBP_QUALITY: u8 = 45;
/// Số frame khung tối đa sau khi sample (Python: ≤45).
pub const MAX_DECOR_FRAMES: usize = 45;
/// Số khung tối đa trong cache frame (Python `MAX_CACHE_ENTRIES`).
pub const MAX_DECOR_CACHE: usize = 50;
/// Số frame video tối đa trích từ nguồn video (khớp số frame khung,
/// không vượt quá giới hạn khung).
pub const MAX_VIDEO_FRAMES: usize = MAX_DECOR_FRAMES;
/// FPS trích video khi không đo được thời lượng (ffprobe lỗi/mất).
const VIDEO_EXTRACT_FPS_FALLBACK: f64 = 10.0;
/// Timeout trích nhiều frame video (phải giải mã toàn bộ video nên
/// lâu hơn lấy 1 frame; quá hạn thì fallback 1 frame ở 0.5s).
const VIDEO_EXTRACT_TIMEOUT_MS: u64 = 30_000;
/// Timeout đo thời lượng video bằng ffprobe.
const VIDEO_PROBE_TIMEOUT_MS: u64 = 5_000;
/// Chiều rộng tối đa của frame video trích ra — bằng đúng kích thước
/// avatar cuối (240px) để `circle_crop` khỏi phải resize lại
/// (Lanczos3 trong debug rất chậm) và đỡ RAM/CPU khi decode.
const VIDEO_EXTRACT_MAX_WIDTH: u32 = 240;
/// Số frame GIF `/stk nhay` (16 frame × 100ms = vòng lặp 1.6s).
pub const NHAY_FRAME_COUNT: usize = 16;
/// Delay mỗi frame GIF nhay (ms) — vòng lặp 16 × 100ms = 1.6s.
pub const NHAY_FRAME_DELAY_MS: u32 = 100;
/// Độ phóng to lớn nhất của khung trong nhịp nhay (108%).
pub const NHAY_MAX_SCALE: f32 = 1.08;
/// Alpha thấp nhất của khung trong nhịp nhay (mờ nhẹ tới 90%).
pub const NHAY_MIN_ALPHA: f32 = 0.90;
/// Hệ số phóng to của `/stk to <số>` so với khung mặc định (+25%).
pub const STK_SCALE_TO: f32 = 1.25;
/// Hệ số thu nhỏ của `/stk nhỏ <số>` so với khung mặc định (−20%).
pub const STK_SCALE_NHO: f32 = 0.8;
/// Kích thước canvas khi phải hạ độ phân giải để GIF vừa 480 KiB.
const NHAY_SMALL_SIZE: u32 = 240;

/// Ảnh sticker đã ghép xong, sẵn sàng upload.
#[derive(Debug, Clone)]
pub struct CompositedSticker {
    /// Bytes ảnh đã mã hóa (WebP, động nếu khung/nguồn động).
    pub bytes: Vec<u8>,
    /// Chiều rộng (luôn bằng canvas, 288).
    pub width: u32,
    /// Chiều cao (luôn bằng canvas, 288).
    pub height: u32,
    /// Số byte của `bytes`.
    pub size: usize,
    /// Chất lượng WebP đã dùng (45, hoặc 30 khi thử lại).
    pub quality: u8,
    /// true khi output có >1 frame thật (đếm từ chunk ANMF).
    pub animated: bool,
    /// Số frame trong output.
    pub frame_count: usize,
    /// Duration từng frame output (ms).
    pub durations_ms: Vec<u32>,
}

#[derive(Debug, Error)]
pub enum StickerCompositeError {
    /// Ảnh gốc rỗng, sai magic byte, hoặc decode thất bại.
    #[error("Ảnh gốc không đọc được: {0}")]
    InvalidSource(String),
    /// Khung rỗng, sai magic byte, hoặc decode thất bại.
    #[error("Khung sticker không đọc được: {0}")]
    InvalidFrame(String),
    /// File khung vượt 10 MB.
    #[error("Tệp khung Discord vượt giới hạn 10 MB ({0} byte).")]
    FrameTooLarge(usize),
    /// Không mã hóa được WebP.
    #[error("Không mã hóa được sticker: {0}")]
    Encode(String),
    /// Lỗi đường FFmpeg (chỉ dùng cho nguồn video: trích nhiều frame,
    /// fallback lấy 1 frame ở 0.5s).
    #[error("Không lấy được frame từ video: {0}")]
    Ffmpeg(String),
    /// Đã thử lại quality + hạ frame mà vẫn vượt giới hạn.
    #[error(
        "Không thể nén sticker xuống dưới {max_bytes} byte (nhỏ nhất đã thử {smallest_bytes} byte)."
    )]
    OutputTooLarge {
        smallest_bytes: usize,
        max_bytes: usize,
    },
}

fn delay_ms(delay: Delay) -> u32 {
    let (num, den) = delay.numer_denom_ms();
    if den == 0 || num == 0 {
        return 50;
    }
    ((num as f64 / den as f64).round() as u32).clamp(10, 1000)
}

/// Decode tất cả frame của 1 ảnh: GIF/APNG/WebP động → nhiều frame kèm
/// delay từng frame (ms); PNG/JPG tĩnh → 1 frame. Trả Err khi không đọc
/// được (caller thử fallback video bằng ffmpeg).
fn decode_frames(buf: &[u8]) -> Result<Vec<(RgbaImage, u32)>, String> {
    if buf.len() < 12 {
        return Err("ảnh quá ngắn, không nhận diện được định dạng".to_string());
    }
    // PNG: APNG thì lấy đủ frame, không thì decode tĩnh như thường.
    if buf.starts_with(&[0x89, b'P', b'N', b'G']) {
        let dec = PngDecoder::new(Cursor::new(buf)).map_err(|e| e.to_string())?;
        if dec.is_apng().unwrap_or(false) {
            let frames = dec
                .apng()
                .map_err(|e| e.to_string())?
                .into_frames()
                .collect_frames()
                .map_err(|e| e.to_string())?;
            return Ok(frames
                .into_iter()
                .map(|f| { let d = delay_ms(f.delay()); (f.into_buffer(), d) })
                .collect());
        }
    }
    // GIF: động hay tĩnh đều đi qua AnimationDecoder.
    if buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a") {
        let dec = GifDecoder::new(Cursor::new(buf)).map_err(|e| e.to_string())?;
        let frames = dec
            .into_frames()
            .collect_frames()
            .map_err(|e| e.to_string())?;
        return Ok(frames
            .into_iter()
            .map(|f| { let d = delay_ms(f.delay()); (f.into_buffer(), d) })
            .collect());
    }
    // WebP: động thì lấy đủ frame qua AnimationDecoder; tĩnh thì
    // decode thường (WebP tĩnh không có chunk ANMF nên into_frames
    // trả rỗng).
    if buf.starts_with(b"RIFF") && &buf[8..12] == b"WEBP" {
        let dec = WebPDecoder::new(Cursor::new(buf)).map_err(|e| e.to_string())?;
        if dec.has_animation() {
            let frames = dec
                .into_frames()
                .collect_frames()
                .map_err(|e| e.to_string())?;
            return Ok(frames
                .into_iter()
                .map(|f| { let d = delay_ms(f.delay()); (f.into_buffer(), d) })
                .collect());
        }
    }
    let img = ImageReader::new(Cursor::new(buf))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    Ok(vec![(img.to_rgba8(), 0)])
}

/// Sample frame khung theo đúng quy tắc Python `get_decor_frames`:
/// tổng ≤45 → giữ hết, duration ≥35ms; ≤75 → step 2, 45/60ms; còn lại
/// step = round(tổng/36) (≥2), duration = orig*1.5 kẹp 40–65ms. Tối đa
/// 45 frame. Trả (frame RGBA 288x288, duration từng frame).
fn sample_decor_frames(frames: Vec<(RgbaImage, u32)>) -> (Vec<RgbaImage>, Vec<u32>) {
    let total = frames.len();
    let mut orig_dur = frames.first().map(|(_, d)| *d).unwrap_or(50);
    if orig_dur < 10 {
        orig_dur = 50;
    }
    let (step, frame_dur) = if total <= MAX_DECOR_FRAMES {
        (1, orig_dur.max(35))
    } else if total <= 75 {
        (2, if orig_dur < 50 { 45 } else { 60 })
    } else {
        let step = ((total as f64 / 36.0).round() as usize).max(2);
        let dur = ((orig_dur as f64 * 1.5).round() as u32).clamp(40, 65);
        (step, dur)
    };
    let mut out = Vec::new();
    for (i, (img, _)) in frames.into_iter().enumerate() {
        if i % step == 0 {
            let img = if img.dimensions() != (CANVAS_SIZE, CANVAS_SIZE) {
                imageops::resize(
                    &img,
                    CANVAS_SIZE,
                    CANVAS_SIZE,
                    FilterType::Triangle,
                )
            } else {
                img
            };
            out.push(img);
            if out.len() >= MAX_DECOR_FRAMES {
                break;
            }
        }
    }
    let durations = vec![frame_dur; out.len()];
    (out, durations)
}

/// Cache frame khung đã decode + sample (Python `DECOR_FRAMES_CACHE`,
/// tối đa 50 khung, đầy thì đuổi khung cũ nhất). Key theo số khung —
/// file khung của 1 số không bao giờ đổi (cùng URL GitHub raw).
struct DecorCache {
    map: HashMap<u32, Arc<(Vec<RgbaImage>, Vec<u32>)>>,
    order: VecDeque<u32>,
}

static DECOR_CACHE: std::sync::LazyLock<Mutex<DecorCache>> =
    std::sync::LazyLock::new(|| {
        Mutex::new(DecorCache {
            map: HashMap::new(),
            order: VecDeque::new(),
        })
    });

fn get_decor_frames(
    decor_id: u32,
    frame_bytes: &[u8],
) -> Result<Arc<(Vec<RgbaImage>, Vec<u32>)>, StickerCompositeError> {
    {
        let cache = DECOR_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache.map.get(&decor_id) {
            return Ok(Arc::clone(hit));
        }
    }
    let frames = decode_frames(frame_bytes).map_err(StickerCompositeError::InvalidFrame)?;
    if frames.is_empty() {
        return Err(StickerCompositeError::InvalidFrame(
            "khung không có frame nào".to_string(),
        ));
    }
    // Khung trắng (decode được nhưng frame đầu không có pixel trang
    // trí nào) thì loại ngay, không đưa vào cache — nếu không mọi /stk
    // với khung đó đều ra sticker không có hiệu ứng cho đến khi
    // restart bot (cache sống theo process, key theo số khung).
    if let Some((first, _)) = frames.first() {
        let total = (first.width() as usize) * (first.height() as usize);
        let need = (total / 1000).max(1);
        if count_visible_pixels(first, need) < need {
            return Err(StickerCompositeError::InvalidFrame(
                "khung trống, không có pixel trang trí nào".to_string(),
            ));
        }
    }
    let entry = Arc::new(sample_decor_frames(frames));
    let mut cache = DECOR_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.map.len() >= MAX_DECOR_CACHE {
        if let Some(old) = cache.order.pop_front() {
            cache.map.remove(&old);
        }
    }
    cache.map.insert(decor_id, Arc::clone(&entry));
    cache.order.push_back(decor_id);
    Ok(entry)
}

/// Crop vuông giữa → resize 240 → cắt TRÒN (Python: crop center square,
/// resize, nhân alpha với mask ellipse). Góc ngoài vòng tròn alpha = 0.
fn circle_crop(frame: &RgbaImage) -> RgbaImage {
    let img = DynamicImage::ImageRgba8(frame.clone())
        .resize_to_fill(AVATAR_SIZE, AVATAR_SIZE, FilterType::Lanczos3)
        .to_rgba8();
    let mut out = RgbaImage::new(AVATAR_SIZE, AVATAR_SIZE);
    let center = AVATAR_SIZE as f32 / 2.0;
    for y in 0..AVATAR_SIZE {
        for x in 0..AVATAR_SIZE {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge_alpha = (center + 0.5 - distance).clamp(0.0, 1.0);
            if edge_alpha <= 0.0 {
                continue;
            }
            let mut pixel = *img.get_pixel(x, y);
            pixel[3] = (pixel[3] as f32 * edge_alpha).round() as u8;
            out.put_pixel(x, y, pixel);
        }
    }
    out
}

/// Ghép 1 frame: canvas TRONG SUỐT 288x288, avatar tròn ở (24,24),
/// khung đè lên trên (Python: paste avatar + alpha_composite khung).
fn compose_frame(avatar: &RgbaImage, decor: &RgbaImage) -> RgbaImage {
    let mut canvas = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
    imageops::overlay(&mut canvas, avatar, OFFSET as i64, OFFSET as i64);
    imageops::overlay(&mut canvas, decor, 0, 0);
    canvas
}

/// Ghép 2 avatar thành 1 ảnh nguồn vuông 240x240 cho /stk đôi: nửa
/// trái avatar A, nửa phải avatar B (mỗi nửa crop fill 120x240).
/// Avatar lỗi/rỗng → nửa đó là màu xám placeholder (không fail lệnh
/// — router báo rõ trong card khi avatar ai đó không lấy được).
/// Trả PNG (không trong suốt) để `compose_sticker` xử lý như nguồn
/// ảnh thường (circle_crop cắt tròn sau).
pub fn compose_duo_source(a: &[u8], b: &[u8]) -> Vec<u8> {
    use image::ImageEncoder;
    let half_w = AVATAR_SIZE / 2;
    let mut out = RgbaImage::new(AVATAR_SIZE, AVATAR_SIZE);
    for (x0, bytes) in [(0u32, a), (half_w, b)] {
        let img = decode_first_frame(bytes)
            .map(|(img, _)| img)
            .unwrap_or_else(|_| {
                RgbaImage::from_pixel(1, 1, image::Rgba([0x88, 0x88, 0x88, 0xff]))
            });
        let half = DynamicImage::ImageRgba8(img)
            .resize_to_fill(half_w, AVATAR_SIZE, FilterType::Lanczos3)
            .to_rgba8();
        imageops::overlay(&mut out, &half, x0 as i64, 0);
    }
    let mut buf = Vec::new();
    let _ = image::codecs::png::PngEncoder::new(&mut buf).write_image(
        out.as_raw(),
        out.width(),
        out.height(),
        image::ExtendedColorType::Rgba8,
    );
    buf
}

/// Chọn 1 góc hue-shift ngẫu nhiên cho chế độ random màu: 60..=300
/// độ — đủ xa màu gốc (không shift gần 0/360°) để màu ra khác rõ,
/// vẫn giữ tông màu rực của khung.
pub fn random_recolor_shift_degrees() -> f32 {
    rand::thread_rng().gen_range(60.0..=300.0)
}

/// Ngưỡng saturation coi là "xám" để colorize thay vì hue-shift
/// thuần (đen/trắng/xám: hue-shift không tác dụng).
const RECOLOR_GRAY_SAT_MAX: f32 = 0.15;
/// Saturation gán cho pixel xám khi colorize — vừa phải: lên màu
/// rõ mà không chói.
const RECOLOR_GRAY_SAT: f32 = 0.6;
/// Lightness clamp cho pixel xám khi colorize: đen (l≈0) / trắng
/// (l≈1) vẫn lên màu thấy rõ thay vì đen/trắng nguyên.
const RECOLOR_GRAY_LIGHT_MIN: f32 = 0.25;
const RECOLOR_GRAY_LIGHT_MAX: f32 = 0.75;

/// Đổi hue của từng pixel theo `degrees` (RGB→HSL→RGB, giữ nguyên
/// alpha/trong suốt). Pixel có màu thì hue-shift như cũ; pixel
/// saturation thấp (xám/đen/trắng) thì COLORIZE thay vì bỏ qua:
/// gán hue = hue gốc + shift, saturation vừa phải, giữ lightness
/// nhưng clamp vào [0.25, 0.75] để đen/trắng vẫn lên màu thấy rõ.
/// `degrees` ≡ 0 (mod 360) → trả ảnh y hệt (không recolor).
pub fn hue_shift_image(img: &RgbaImage, degrees: f32) -> RgbaImage {
    let shift = degrees.rem_euclid(360.0);
    if shift == 0.0 {
        return img.clone();
    }
    let mut out = RgbaImage::new(img.width(), img.height());
    for (x, y, p) in img.enumerate_pixels() {
        let (r, g, b, a) = (p[0], p[1], p[2], p[3]);
        if a == 0 {
            out.put_pixel(x, y, *p);
            continue;
        }
        let (h, s, l) = rgb_to_hsl(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        let (nh, ns, nl) = if s < RECOLOR_GRAY_SAT_MAX {
            // COLORIZE: xám/đen/trắng → màu bão hòa vừa, giữ sáng/tối.
            (
                (h + shift).rem_euclid(360.0),
                RECOLOR_GRAY_SAT,
                l.clamp(RECOLOR_GRAY_LIGHT_MIN, RECOLOR_GRAY_LIGHT_MAX),
            )
        } else {
            ((h + shift).rem_euclid(360.0), s, l)
        };
        let (nr, ng, nb) = hsl_to_rgb(nh, ns, nl);
        out.put_pixel(
            x,
            y,
            image::Rgba([
                (nr.clamp(0.0, 1.0) * 255.0).round() as u8,
                (ng.clamp(0.0, 1.0) * 255.0).round() as u8,
                (nb.clamp(0.0, 1.0) * 255.0).round() as u8,
                a,
            ]),
        );
    }
    out
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) * 60.0
    } else if max == g {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h2 = h / 60.0;
    let x = c * (1.0 - (h2 % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h2 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

/// Đếm số frame thật của WebP động = số chunk ANMF trong bytes.
/// Dùng để kiểm chứng output (không tin cờ tính sẵn).
pub fn count_webp_frames(bytes: &[u8]) -> usize {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return 0;
    }
    bytes.windows(4).filter(|w| *w == b"ANMF").count()
}

/// Chỉ decode FRAME ĐẦU của 1 file ảnh (APNG/GIF/WebP động hoặc
/// PNG/JPG tĩnh), không decode hết các frame còn lại — dùng cho ảnh
/// xem trước trong thẻ chi tiết mục (20 khung/trang, decode đủ frame
/// sẽ rất nặng). Trả (ảnh RGBA, có phải ảnh động không). Frame đầu
/// là ảnh tĩnh xem trước thật của khung đó.
pub fn decode_first_frame(bytes: &[u8]) -> Result<(RgbaImage, bool), String> {
    if bytes.len() < 12 {
        return Err("ảnh quá ngắn, không nhận diện được định dạng".to_string());
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let dec = PngDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        if dec.is_apng().unwrap_or(false) {
            let mut frames = dec.apng().map_err(|e| e.to_string())?.into_frames();
            let Some(f) = frames.next() else {
                return Err("APNG không có frame nào".to_string());
            };
            let f = f.map_err(|e| e.to_string())?;
            return Ok((f.into_buffer(), true));
        }
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let dec = GifDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        let mut frames = dec.into_frames();
        let Some(f) = frames.next() else {
            return Err("GIF không có frame nào".to_string());
        };
        let f = f.map_err(|e| e.to_string())?;
        return Ok((f.into_buffer(), true));
    }
    if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let dec = WebPDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        if dec.has_animation() {
            let mut frames = dec.into_frames();
            let Some(f) = frames.next() else {
                return Err("WebP động không có frame nào".to_string());
            };
            let f = f.map_err(|e| e.to_string())?;
            return Ok((f.into_buffer(), true));
        }
    }
    let img = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    Ok((img.to_rgba8(), false))
}

/// Frame ĐẦU của 1 file khung APNG/PNG/GIF/WebP, encode lại thành PNG.
/// Ảnh xem trước THẬT cho thẻ Canvas chi tiết mục (`stk dis muc <m>`):
/// đúng frame đầu của khung đó, giữ nguyên nền trong suốt — không dùng
/// ảnh minh họa bịa. Khung APNG động vẫn chỉ lấy frame đầu làm ảnh tĩnh
/// xem trước (ảnh động xem trước không gửi được qua Canvas PNG).
pub fn first_frame_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let (first, _) = decode_first_frame(bytes)?;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            first.as_raw(),
            first.width(),
            first.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Đếm pixel nhìn thấy được (alpha > 30) trong 1 frame RGBA — dừng
/// sớm khi đủ `can` pixel (khung thật có hàng nghìn pixel nên dừng
/// ngay; khung trắng phải quét hết ảnh, vẫn rẻ ở 288x288).
fn count_visible_pixels(img: &RgbaImage, can: usize) -> usize {
    let mut n = 0usize;
    for p in img.pixels() {
        if p[3] > 30 {
            n += 1;
            if n >= can {
                break;
            }
        }
    }
    n
}

/// Frame đầu của 1 khung có đủ nội dung nhìn thấy được không (alpha
/// > 30, ≥0.1% tổng số pixel). Khung Discord thật luôn có hàng nghìn
/// pixel trang trí ở frame đầu (mẫu 5 khung thật: frame đầu ≥1875 px
/// trên lưới mẫu bước 2, tức ≥7500 px thật); file PNG trắng/trong
/// suốt (tải dở, ghi nhầm tên, cache hỏng) có 0 px → false để
/// caller tải lại thay vì ghép ra sticker không có hiệu ứng.
pub fn decor_frame_is_usable(bytes: &[u8]) -> bool {
    let Ok((first, _)) = decode_first_frame(bytes) else {
        return false;
    };
    let total = (first.width() as usize) * (first.height() as usize);
    let need = (total / 1000).max(1);
    count_visible_pixels(&first, need) >= need
}

/// Frame ĐẦU của 1 sticker WebP đã ghép, encode lại thành WebP TĨNH
/// (1 frame, quality 45 như `compose_sticker`). Dùng cho URL tĩnh
/// (`staticImgUrl`) khi gửi sticker: mobile decode trường tĩnh bằng
/// bộ giải mã ảnh tĩnh nên WebP động ở đó rớt (chỉ PC xem được),
/// trong khi desktop dùng `webp.url` nên vẫn xem được. Ảnh tĩnh thì
/// frame đầu chính là toàn bộ ảnh.
pub fn first_frame_webp(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (first, _) = decode_first_frame(bytes)?;
    encode_webp(&[first], &[100], WEBP_QUALITY).map_err(|e| e.to_string())
}

/// Encode các frame thành WebP: 1 frame → WebP tĩnh thường; nhiều
/// frame → WebP động (`webp::AnimEncoder`, loop 0, timestamps cộng
/// dồn theo duration). Quality 45, method 2 như Python.
fn encode_webp(
    frames: &[RgbaImage],
    durations_ms: &[u32],
    quality: u8,
) -> Result<Vec<u8>, StickerCompositeError> {
    let quality = quality.clamp(1, 100);
    if frames.len() == 1 {
        let (w, h) = frames[0].dimensions();
        return Ok(webp::Encoder::from_rgba(frames[0].as_raw(), w, h)
            .encode(quality as f32)
            .to_vec());
    }
    let mut config = webp::WebPConfig::new()
        .map_err(|_| StickerCompositeError::Encode("không khởi tạo được WebPConfig".to_string()))?;
    config.lossless = 0;
    config.alpha_compression = 1;
    config.quality = quality as f32;
    config.method = 2;
    let mut enc = webp::AnimEncoder::new(CANVAS_SIZE, CANVAS_SIZE, &config);
    enc.set_loop_count(0);
    let mut ts: i32 = 0;
    for (frame, dur) in frames.iter().zip(durations_ms.iter()) {
        enc.add_frame(webp::AnimFrame::from_rgba(
            frame.as_raw(),
            CANVAS_SIZE,
            CANVAS_SIZE,
            ts,
        ));
        ts = ts.saturating_add(*dur as i32);
    }
    enc.try_encode()
        .map(|m| m.to_vec())
        .map_err(|e| StickerCompositeError::Encode(format!("{e:?}")))
}

/// Đường dẫn binary FFmpeg (env FFMPEG_PATH, mặc định `ffmpeg`).
fn ffmpeg_bin() -> String {
    std::env::var("FFMPEG_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "ffmpeg".to_string())
}

/// Chạy 1 process với timeout: poll `try_wait` mỗi 50ms, quá hạn thì
/// kill tiến trình (không để ffmpeg giải mã video dài chạy mãi).
/// `capture_stdout` = true thì trả stdout — chỉ dùng cho lệnh ra
/// rất ít chữ (ffprobe đo duration); output lớn sẽ tắc pipe.
fn run_process_timeout(
    bin: &str,
    args: &[String],
    capture_stdout: bool,
    timeout_ms: u64,
) -> Result<(std::process::ExitStatus, String), String> {
    let mut child = std::process::Command::new(bin)
        .args(args)
        .stdout(if capture_stdout {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("không chạy được {bin}: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if capture_stdout {
                    if let Some(mut stdout) = child.stdout.take() {
                        use std::io::Read;
                        let _ = stdout.read_to_string(&mut out);
                    }
                }
                return Ok((status, out));
            }
            Ok(None) => {
                if start.elapsed() > std::time::Duration::from_millis(timeout_ms) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{bin} quá {} giây", timeout_ms / 1000));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(format!("chờ {bin} lỗi: {e}")),
        }
    }
}

/// Chạy ffmpeg với timeout (quá hạn thì kill tiến trình).
fn run_ffmpeg_timeout(args: &[String], timeout_ms: u64) -> Result<(), String> {
    match run_process_timeout(&ffmpeg_bin(), args, false, timeout_ms) {
        Ok((status, _)) if status.success() => Ok(()),
        Ok((status, _)) => Err(format!("ffmpeg thoát với mã {status}")),
        Err(e) => Err(e),
    }
}

/// Đường dẫn binary FFprobe (env FFPROBE_PATH, mặc định `ffprobe`).
fn ffprobe_bin() -> String {
    std::env::var("FFPROBE_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "ffprobe".to_string())
}

/// Đo thời lượng video (giây) bằng ffprobe. Trả None khi không chạy
/// được ffprobe / không parse được (caller fallback FPS cố định).
fn probe_video_duration(path: &Path) -> Option<f64> {
    let args = vec![
        "-v".to_string(),
        "error".to_string(),
        "-show_entries".to_string(),
        "format=duration".to_string(),
        "-of".to_string(),
        "default=noprint_wrappers=1:nokey=1".to_string(),
        path.to_string_lossy().to_string(),
    ];
    let (status, out) =
        run_process_timeout(&ffprobe_bin(), &args, true, VIDEO_PROBE_TIMEOUT_MS).ok()?;
    if !status.success() {
        return None;
    }
    let d: f64 = out.trim().parse().ok()?;
    if d.is_finite() && d > 0.0 {
        Some(d)
    } else {
        None
    }
}

/// Trích `count` frame từ video, trải đều theo thời lượng (fps =
/// count / duration; không đo được duration thì fps = 10). Frame
/// trích ra thu nhỏ còn tối đa 240px bề ngang (= kích thước avatar
/// cuối) để đỡ RAM/CPU. Trả ảnh RGBA theo thứ tự thời gian.
fn extract_video_frames(path: &Path, count: usize) -> Result<Vec<RgbaImage>, String> {
    if count == 0 {
        return Err("số frame video cần trích bằng 0".to_string());
    }
    let fps = match probe_video_duration(path) {
        Some(d) => (count as f64 / d).clamp(0.05, 60.0),
        None => VIDEO_EXTRACT_FPS_FALLBACK,
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("stk-vid-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("tạo thư mục tạm lỗi: {e}"))?;
    let pattern = dir.join("frame-%03d.png");
    let vf = format!("fps={fps:.6},scale={VIDEO_EXTRACT_MAX_WIDTH}:-2");
    let args = vec![
        "-y".to_string(),
        "-i".to_string(),
        path.to_string_lossy().to_string(),
        "-vf".to_string(),
        vf,
        "-frames:v".to_string(),
        count.to_string(),
        pattern.to_string_lossy().to_string(),
    ];
    if let Err(e) = run_ffmpeg_timeout(&args, VIDEO_EXTRACT_TIMEOUT_MS) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("đọc thư mục frame tạm lỗi: {e}"))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "png").unwrap_or(false))
        .collect();
    entries.sort();
    let mut frames = Vec::new();
    for p in entries {
        let bytes = std::fs::read(&p).map_err(|e| format!("đọc frame video lỗi: {e}"))?;
        if let Ok(mut decoded) = decode_frames(&bytes) {
            if let Some((img, _)) = decoded.drain(..).next() {
                frames.push(img);
            }
        }
        if frames.len() >= count {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    if frames.is_empty() {
        return Err("ffmpeg không trích được frame nào từ video".to_string());
    }
    Ok(frames)
}

/// Decode nguồn; không đọc được bằng `image` thì thử ffmpeg trích
/// nhiều frame video trải đều theo thời lượng (khớp số frame khung),
/// lỗi thì fallback lấy 1 frame ở 0.5s (Python
/// `process_discord_decor`). Cần đường dẫn file nguồn trên đĩa
/// (`source_path`) cho ffmpeg. `video_frame_target` = số frame video
/// muốn trích (bằng số frame khung, tối đa 45).
fn decode_source(
    source: &[u8],
    source_path: Option<&Path>,
    video_frame_target: usize,
) -> Result<Vec<(RgbaImage, u32)>, StickerCompositeError> {
    match decode_frames(source) {
        Ok(frames) if !frames.is_empty() => return Ok(frames),
        _ => {}
    }
    let Some(path) = source_path else {
        return Err(StickerCompositeError::InvalidSource(
            "không đọc được định dạng ảnh hoặc video được reply".to_string(),
        ));
    };
    // Video: trích nhiều frame để giữ chuyển động; lỗi thì fallback
    // 1 frame ở 0.5s như trước.
    if let Ok(imgs) = extract_video_frames(path, video_frame_target.max(1)) {
        return Ok(imgs.into_iter().map(|img| (img, 0)).collect());
    }
    let out = std::env::temp_dir().join(format!("stk-vid-{}.png", std::process::id()));
    let args = vec![
        "-y".to_string(),
        "-ss".to_string(),
        "00:00:00.5".to_string(),
        "-i".to_string(),
        path.to_string_lossy().to_string(),
        "-vframes".to_string(),
        "1".to_string(),
        out.to_string_lossy().to_string(),
    ];
    if let Err(e) = run_ffmpeg_timeout(&args, 10_000) {
        return Err(StickerCompositeError::Ffmpeg(e));
    }
    let bytes = std::fs::read(&out).map_err(|e| {
        StickerCompositeError::InvalidSource(format!("đọc frame video lỗi: {e}"))
    })?;
    let _ = std::fs::remove_file(&out);
    decode_frames(&bytes).map_err(|e| StickerCompositeError::InvalidSource(e))
}

/// Ảnh GIF đã ghép xong, sẵn sàng gửi qua đường GIF riêng của Zalo.
#[derive(Debug, Clone)]
pub struct CompositedGif {
    /// Bytes GIF động (1 frame nếu nguồn + khung đều tĩnh).
    pub bytes: Vec<u8>,
    /// Chiều rộng (luôn bằng canvas, 288).
    pub width: u32,
    /// Chiều cao (luôn bằng canvas, 288).
    pub height: u32,
    /// Số byte của `bytes`.
    pub size: usize,
    /// true khi output có >1 frame thật.
    pub animated: bool,
    /// Số frame trong output.
    pub frame_count: usize,
    /// Duration từng frame output (ms).
    pub durations_ms: Vec<u32>,
    /// Delay từng frame khi các frame đều nhau (nhay) — bằng durations_ms[0].
    pub frame_delay_ms: u32,
    /// Tổng thời lượng 1 vòng lặp (ms) = tổng durations_ms.
    pub loop_ms: u32,
}

/// Ghép khung Discord vào ảnh/sticker nguồn theo đúng pipeline Python
/// (xem đầu file). `source_path` là file nguồn trên đĩa, chỉ dùng khi
/// nguồn là video (ffmpeg trích nhiều frame; fallback 1 frame ở
/// 0.5s). Chạy trong `spawn_blocking` vì decode/resize/encode là CPU
/// nặng. Trả (frame RGBA 288x288 đã ghép, duration từng frame ms) —
/// dùng chung cho cả WebP (`compose_sticker`) lẫn GIF (`compose_gif`).
/// `hue_shift_degrees`: chế độ random màu — Some(độ) thì hue-shift
/// từng frame KHUNG (không đụng avatar, không đụng cache khung gốc);
/// None = giữ màu gốc.
/// `transform`: `/stk to|nhỏ|xoay` — Some thì biến đổi từng frame
/// KHUNG (sau recolor, trước khi ghép lên avatar); None = giữ nguyên.
fn compose_frames(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
    hue_shift_degrees: Option<f32>,
    transform: Option<DecorTransform>,
) -> Result<(Vec<RgbaImage>, Vec<u32>), StickerCompositeError> {
    if source.is_empty() {
        return Err(StickerCompositeError::InvalidSource("ảnh gốc rỗng".to_string()));
    }
    if frame.is_empty() {
        return Err(StickerCompositeError::InvalidFrame("khung rỗng".to_string()));
    }
    if frame.len() > MAX_FRAME_BYTES {
        return Err(StickerCompositeError::FrameTooLarge(frame.len()));
    }
    let decor = get_decor_frames(decor_id, frame)?;
    // Recolor: shift trên BẢN COPY từng frame khung (cache gốc giữ
    // nguyên để lần sau TẮT vẫn ra màu gốc); khung APNG động thì shift
    // đủ mọi frame nên chuyển động giữ nguyên, chỉ màu đổi.
    let shifted_frames: Option<Vec<RgbaImage>> = hue_shift_degrees
        .map(|deg| decor.0.iter().map(|f| hue_shift_image(f, deg)).collect());
    let decor_frames: &[RgbaImage] = match &shifted_frames {
        Some(v) => v,
        None => &decor.0,
    };
    // Biến đổi khung (`/stk to|nhỏ|xoay`): làm trên BẢN COPY từng
    // frame (cache gốc giữ nguyên); khung APNG động thì biến đổi đủ
    // mọi frame nên chuyển động giữ nguyên, chỉ cỡ/góc đổi.
    let transformed_frames: Option<Vec<RgbaImage>> = transform
        .filter(|t| !t.is_identity())
        .map(|t| {
            decor_frames
                .iter()
                .map(|f| transform_decor_frame(f, t))
                .collect()
        });
    let decor_frames: &[RgbaImage] = match &transformed_frames {
        Some(v) => v,
        None => decor_frames,
    };
    let durations = &decor.1;
    // Video nguồn trích đúng số frame khung để chuyển động khớp 1:1
    // (tối đa 45); ít hơn thì avatar quay vòng như trước.
    let source_frames = decode_source(
        source,
        source_path,
        decor_frames.len().min(MAX_VIDEO_FRAMES),
    )?;
    // Cắt tròn avatar (từng frame nếu nguồn động), ghép từng frame khung
    // lên frame avatar (avatar quay vòng như Python).
    let avatars: Vec<RgbaImage> = source_frames
        .iter()
        .map(|(img, _)| circle_crop(img))
        .collect();
    let composed: Vec<RgbaImage> = decor_frames
        .iter()
        .enumerate()
        .map(|(i, decor)| compose_frame(&avatars[i % avatars.len()], decor))
        .collect();
    Ok((composed, durations.clone()))
}

/// Encode các frame thành GIF động (`image` crate `GifEncoder`,
/// loop vô hạn, delay từng frame theo duration). GIF chỉ có alpha
/// 1 bit nên viền cắt tròn nửa trong suốt sẽ về trong suốt/đục —
/// chấp nhận được cho file GIF chia sẻ (khác sticker WebP giữ
/// alpha đầy đủ). 1 frame → GIF tĩnh 1 frame.
fn encode_gif(
    frames: &[RgbaImage],
    durations_ms: &[u32],
) -> Result<Vec<u8>, StickerCompositeError> {
    use image::codecs::gif::GifEncoder;
    let mut buf = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut buf);
        enc.set_repeat(Repeat::Infinite)
            .map_err(|e| StickerCompositeError::Encode(format!("{e}")))?;
        let gif_frames: Vec<image::Frame> = frames
            .iter()
            .zip(durations_ms.iter())
            .map(|(img, dur)| {
                image::Frame::from_parts(
                    img.clone(),
                    0,
                    0,
                    Delay::from_numer_denom_ms((*dur).max(10), 1),
                )
            })
            .collect();
        enc.encode_frames(gif_frames)
            .map_err(|e| StickerCompositeError::Encode(format!("{e}")))?;
    }
    Ok(buf)
}

/// Ghép khung Discord vào ảnh/sticker nguồn rồi xuất FILE GIF ĐỘNG
/// (thay vì sticker WebP) — dùng cho `/stk gif <n>`. Nguồn động
/// (GIF/APNG/WebP/video nhiều frame) + khung động → GIF giữ chuyển
/// động; nguồn tĩnh + khung tĩnh → GIF 1 frame. Vượt 480 KiB thì hạ
/// nửa số frame (nhân đôi duration) cho tới khi vừa — vẫn quá thì
/// báo lỗi rõ. Tối đa 45 frame (~2.9s ở duration khung 35–65ms).
pub fn compose_gif(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
) -> Result<CompositedGif, StickerCompositeError> {
    let (composed, durations) =
        compose_frames(source, frame, decor_id, source_path, None, None)?;
    let mut frames = composed;
    let mut durs = durations;
    loop {
        let bytes = encode_gif(&frames, &durs)?;
        if bytes.len() <= MAX_OUTPUT_BYTES {
            return Ok(CompositedGif {
                size: bytes.len(),
                bytes,
                width: CANVAS_SIZE,
                height: CANVAS_SIZE,
                animated: frames.len() > 1,
                frame_count: frames.len(),
                durations_ms: durs.clone(),
                frame_delay_ms: durs.first().copied().unwrap_or(0),
                loop_ms: durs.iter().sum(),
            });
        }
        if frames.len() > 1 {
            let mut kept_frames = Vec::new();
            let mut kept_durs = Vec::new();
            for (i, fr) in frames.into_iter().enumerate() {
                if i % 2 == 0 {
                    kept_frames.push(fr);
                    kept_durs.push(durs[i] * 2);
                }
            }
            frames = kept_frames;
            durs = kept_durs;
            continue;
        }
        return Err(StickerCompositeError::OutputTooLarge {
            smallest_bytes: bytes.len(),
            max_bytes: MAX_OUTPUT_BYTES,
        });
    }
}

/// Ghép khung Discord vào ảnh/sticker nguồn rồi xuất sticker WebP
/// động (xem pipeline ở đầu file). Chạy trong `spawn_blocking` vì
/// decode/resize/encode là CPU nặng.
pub fn compose_sticker(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
    hue_shift_degrees: Option<f32>,
) -> Result<CompositedSticker, StickerCompositeError> {
    compose_sticker_with_transform(source, frame, decor_id, source_path, hue_shift_degrees, None)
}

/// Như [`compose_sticker`] nhưng biến đổi khung trước khi ghép
/// (`/stk to|nhỏ|xoay` — `transform`: Some(cỡ/góc), None = giữ
/// nguyên). Recolor (hue-shift) áp trước, transform áp sau.
pub fn compose_sticker_with_transform(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
    hue_shift_degrees: Option<f32>,
    transform: Option<DecorTransform>,
) -> Result<CompositedSticker, StickerCompositeError> {
    let (composed, durations) =
        compose_frames(source, frame, decor_id, source_path, hue_shift_degrees, transform)?;
    // Encode; vượt 480 KiB thì thử lại quality 30, rồi hạ nửa số
    // frame (nhân đôi duration) — vẫn quá thì báo lỗi rõ.
    let mut quality = WEBP_QUALITY;
    let mut frames = composed;
    let mut durs = durations;
    loop {
        let bytes = encode_webp(&frames, &durs, quality)?;
        if bytes.len() <= MAX_OUTPUT_BYTES {
            let animated = count_webp_frames(&bytes) > 1;
            return Ok(CompositedSticker {
                size: bytes.len(),
                bytes,
                width: CANVAS_SIZE,
                height: CANVAS_SIZE,
                quality,
                animated,
                frame_count: frames.len(),
                durations_ms: durs,
            });
        }
        if quality > 30 {
            quality = 30;
            continue;
        }
        if frames.len() > 1 {
            let mut kept_frames = Vec::new();
            let mut kept_durs = Vec::new();
            for (i, fr) in frames.into_iter().enumerate() {
                if i % 2 == 0 {
                    kept_frames.push(fr);
                    kept_durs.push(durs[i] * 2);
                }
            }
            frames = kept_frames;
            durs = kept_durs;
            continue;
        }
        return Err(StickerCompositeError::OutputTooLarge {
            smallest_bytes: bytes.len(),
            max_bytes: MAX_OUTPUT_BYTES,
        });
    }
}

/// Nhịp nhay của khung ở frame thứ `i` trong `n` frame: scale
/// 1.00 → 1.08 → 1.00 + alpha 1.00 → 0.90 → 1.00 (cosin 1 vòng,
/// bắt đầu và kết thúc ở trạng thái gốc để vòng lặp liền mạch).
fn nhay_pulse(i: usize, n: usize) -> (f32, f32) {
    let n = n.max(1) as f32;
    let phase = (i as f32 / n) * std::f32::consts::TAU;
    let k = 0.5 - 0.5 * phase.cos();
    (
        1.0 + (NHAY_MAX_SCALE - 1.0) * k,
        1.0 - (1.0 - NHAY_MIN_ALPHA) * k,
    )
}

/// Phóng to khung quanh tâm canvas theo `scale` rồi nhân alpha theo
/// `alpha`. Khung phóng to bị cắt ở viền canvas (overlay cắt tự
/// động) → hiệu ứng zoom vào; alpha < 1 → nhịp mờ nhẹ.
fn pulse_decor_frame(decor: &RgbaImage, scale: f32, alpha: f32) -> RgbaImage {
    let w = ((CANVAS_SIZE as f32) * scale).round().max(1.0) as u32;
    let resized = if w == CANVAS_SIZE {
        decor.clone()
    } else {
        imageops::resize(decor, w, w, FilterType::Triangle)
    };
    let mut out = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
    let off = (CANVAS_SIZE as i64 - w as i64) / 2;
    imageops::overlay(&mut out, &resized, off, off);
    if alpha < 1.0 {
        for p in out.pixels_mut() {
            p[3] = (p[3] as f32 * alpha).round() as u8;
        }
    }
    out
}

/// Biến đổi khung trước khi ghép (`/stk to|nhỏ|xoay`): chỉ biến
/// đổi KHUNG, avatar giữ nguyên. `scale` là tỉ lệ khung so với mặc
/// định (1.0 = giữ nguyên; to = [`STK_SCALE_TO`], nhỏ =
/// [`STK_SCALE_NHO`]); `rotate_degrees` là góc xoay quanh tâm
/// canvas, chiều kim đồng hồ, [-180, 180] (0 = không xoay). Nền
/// ngoài khung giữ trong suốt (alpha = 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecorTransform {
    pub scale: f32,
    pub rotate_degrees: f32,
}

impl DecorTransform {
    /// Chỉ đổi cỡ (xoay = 0).
    pub fn scale(scale: f32) -> Self {
        Self {
            scale,
            rotate_degrees: 0.0,
        }
    }

    /// Chỉ xoay quanh tâm (cỡ = 1).
    pub fn rotate(degrees: f32) -> Self {
        Self {
            scale: 1.0,
            rotate_degrees: degrees,
        }
    }

    /// true khi không đổi gì (cỡ 1 + xoay 0) — khỏi biến đổi.
    pub fn is_identity(&self) -> bool {
        (self.scale - 1.0).abs() < f32::EPSILON && self.rotate_degrees.abs() < f32::EPSILON
    }
}

/// Xoay 1 frame 288x288 quanh tâm canvas theo `degrees` (chiều kim
/// đồng hồ, y hướng xuống). Lấy mẫu song tuyến tính (bilinear) từ
/// ảnh gốc bằng ánh xạ ngược; pixel ngoài ảnh gốc → trong suốt nên
/// nền giữ trong suốt, alpha của khung được giữ nguyên.
fn rotate_decor_frame(decor: &RgbaImage, degrees: f32) -> RgbaImage {
    let rad = degrees.to_radians();
    let (sin, cos) = rad.sin_cos();
    let c = CANVAS_SIZE as f32 / 2.0;
    let mut out = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
    for y in 0..CANVAS_SIZE {
        for x in 0..CANVAS_SIZE {
            // Ánh xạ ngược: điểm đích quay -θ quanh tâm → điểm nguồn.
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let sx = cos * dx + sin * dy + c - 0.5;
            let sy = -sin * dx + cos * dy + c - 0.5;
            let x0 = sx.floor() as i64;
            let y0 = sy.floor() as i64;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            for (ox, oy, w) in [
                (0i64, 0i64, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                let (px, py) = (x0 + ox, y0 + oy);
                if !(0..CANVAS_SIZE as i64).contains(&px)
                    || !(0..CANVAS_SIZE as i64).contains(&py)
                    || w <= 0.0
                {
                    continue;
                }
                let p = decor.get_pixel(px as u32, py as u32);
                // Nhân trước alpha để viền nửa trong suốt không bị
                // lem màu của pixel trong suốt kề bên.
                let a = p[3] as f32 / 255.0;
                for i in 0..3 {
                    acc[i] += p[i] as f32 * a * w;
                }
                acc[3] += p[3] as f32 * w;
                wsum += w;
            }
            if wsum <= 0.0 || acc[3] <= 0.5 {
                continue;
            }
            let a = acc[3] / wsum;
            let mut px = image::Rgba([0, 0, 0, 0]);
            for i in 0..3 {
                // Chia lại alpha (un-premultiply) để màu gốc giữ nguyên.
                px[i] = ((acc[i] / wsum) / (a / 255.0)).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = a.round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x, y, px);
        }
    }
    out
}

/// Áp biến đổi lên 1 frame khung 288x288: phóng to/thu nhỏ quanh
/// tâm trước (khung to quá bị cắt ở viền canvas như nhịp nhay),
/// rồi xoay quanh tâm. `identity` → trả khung gốc, không copy.
pub fn transform_decor_frame(decor: &RgbaImage, transform: DecorTransform) -> RgbaImage {
    if transform.is_identity() {
        return decor.clone();
    }
    let scaled = if (transform.scale - 1.0).abs() < f32::EPSILON {
        decor.clone()
    } else {
        pulse_decor_frame(decor, transform.scale, 1.0)
    };
    if transform.rotate_degrees.abs() < f32::EPSILON {
        scaled
    } else {
        rotate_decor_frame(&scaled, transform.rotate_degrees)
    }
}

/// Encode các frame RGBA thành 1 file GIF động lặp vô hạn.
/// Làm khung Discord tĩnh chuyển động (`/stk nhay`): khung nhấp
/// nháy/phóng to-thu nhỏ theo nhịp cosin, ghép lên ảnh nguồn rồi
/// encode thành 1 file GIF động lặp vô hạn (16 frame × 100ms =
/// vòng lặp 1.6s, canvas 288x288 như sticker thường).
///
/// - Khung vốn đã động (APNG nhiều frame): nhịp nhay áp lên TỪNG
///   frame khung (quay vòng) nên vừa giữ chuyển động gốc của khung
///   vừa thêm nhịp phóng to-thu nhỏ — không mất hiệu ứng gốc.
/// - Nguồn động (GIF/APNG/WebP nhiều frame, video qua ffmpeg):
///   frame nguồn quay vòng theo frame GIF; video lỗi ffmpeg thì
///   fallback 1 frame ở 0.5s như `compose_sticker` rồi vẫn nhay
///   bình thường — không crash, không treo (ffmpeg đã có timeout).
/// - Vượt 480 KiB thì bỏ nửa frame (nhân đôi delay, giữ nguyên
///   1.6s/vòng) rồi hạ canvas còn 240px; vẫn quá thì báo lỗi rõ.
pub fn compose_nhay_gif(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
) -> Result<CompositedGif, StickerCompositeError> {
    if source.is_empty() {
        return Err(StickerCompositeError::InvalidSource("ảnh gốc rỗng".to_string()));
    }
    if frame.is_empty() {
        return Err(StickerCompositeError::InvalidFrame("khung rỗng".to_string()));
    }
    if frame.len() > MAX_FRAME_BYTES {
        return Err(StickerCompositeError::FrameTooLarge(frame.len()));
    }
    let decor = get_decor_frames(decor_id, frame)?;
    let decor_frames = &decor.0;
    // Nguồn động trích đủ frame như `compose_sticker` (video: số
    // frame khớp số frame khung, tối đa 45); ít hơn thì quay vòng.
    let source_frames = decode_source(
        source,
        source_path,
        decor_frames.len().min(MAX_VIDEO_FRAMES),
    )?;
    let avatars: Vec<RgbaImage> = source_frames
        .iter()
        .map(|(img, _)| circle_crop(img))
        .collect();
    let mut frames: Vec<RgbaImage> = (0..NHAY_FRAME_COUNT)
        .map(|i| {
            let (scale, alpha) = nhay_pulse(i, NHAY_FRAME_COUNT);
            let pulsed =
                pulse_decor_frame(&decor_frames[i % decor_frames.len()], scale, alpha);
            compose_frame(&avatars[i % avatars.len()], &pulsed)
        })
        .collect();
    let mut delay = NHAY_FRAME_DELAY_MS;
    let mut durs = vec![delay; frames.len()];
    let mut size = CANVAS_SIZE;
    loop {
        let bytes = encode_gif(&frames, &durs)?;
        if bytes.len() <= MAX_OUTPUT_BYTES {
            return Ok(CompositedGif {
                size: bytes.len(),
                bytes,
                width: size,
                height: size,
                animated: frames.len() > 1,
                frame_count: frames.len(),
                durations_ms: durs,
                frame_delay_ms: delay,
                loop_ms: delay * frames.len() as u32,
            });
        }
        if frames.len() > 8 {
            let mut kept = Vec::new();
            let mut kept_durs = Vec::new();
            for (i, fr) in frames.into_iter().enumerate() {
                if i % 2 == 0 {
                    kept.push(fr);
                    kept_durs.push(durs[i] * 2);
                }
            }
            frames = kept;
            durs = kept_durs;
            delay *= 2;
            continue;
        }
        if size > NHAY_SMALL_SIZE {
            size = NHAY_SMALL_SIZE;
            frames = frames
                .into_iter()
                .map(|f| imageops::resize(&f, size, size, FilterType::Triangle))
                .collect();
            continue;
        }
        return Err(StickerCompositeError::OutputTooLarge {
            smallest_bytes: bytes.len(),
            max_bytes: MAX_OUTPUT_BYTES,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn solid_rgba(w: u32, h: u32, px: Rgba<u8>) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for p in img.pixels_mut() {
            *p = px;
        }
        img
    }

    fn png_bytes(image: &RgbaImage) -> Vec<u8> {
        use image::ImageEncoder;
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new(&mut buf)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        buf
    }

    /// Dựng APNG `n` frame (mỗi frame 1 màu khác nhau ở ô vuông giữa,
    /// góc trong suốt như khung Discord thật), delay `dur_ms`.
    fn apng_bytes(n: u32, dur_ms: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = png::Encoder::new(&mut buf, CANVAS_SIZE, CANVAS_SIZE);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_animated(n, 0).unwrap();
        let mut w = enc.write_header().unwrap();
        for i in 0..n {
            let mut frame = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
            let px = Rgba([(i * 40 % 256) as u8, 120, 200, 255]);
            for y in 84..204 {
                for x in 84..204 {
                    frame.put_pixel(x, y, px);
                }
            }
            w.set_frame_delay(dur_ms, 1000).unwrap();
            w.write_image_data(frame.as_raw()).unwrap();
        }
        w.finish().unwrap();
        buf
    }

    /// Dựng APNG `n` frame mà hoạ tiết nằm NGOÀI vòng tròn avatar
    /// (viền 10px quanh mép canvas, như khung Discord thật): dùng để
    /// bắt lỗi composite làm mất hiệu ứng khung — test cũ chỉ vẽ ô
    /// vuông giữa (nằm trong vòng tròn) nên không bắt được.
    fn apng_ring_bytes(n: u32, dur_ms: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = png::Encoder::new(&mut buf, CANVAS_SIZE, CANVAS_SIZE);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_animated(n, 0).unwrap();
        let mut w = enc.write_header().unwrap();
        for i in 0..n {
            let mut frame = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
            let px = Rgba([(i * 40 % 256) as u8, 120, 200, 255]);
            for y in 0..CANVAS_SIZE {
                for x in 0..CANVAS_SIZE {
                    if x < 10 || x >= CANVAS_SIZE - 10 || y < 10 || y >= CANVAS_SIZE - 10 {
                        frame.put_pixel(x, y, px);
                    }
                }
            }
            w.set_frame_delay(dur_ms, 1000).unwrap();
            w.write_image_data(frame.as_raw()).unwrap();
        }
        w.finish().unwrap();
        buf
    }

    /// Dựng GIF động `n` frame bằng `image` crate.
    fn gif_bytes(n: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut buf);
            let frames: Vec<image::Frame> = (0..n)
                .map(|i| {
                    let px = Rgba([(i * 60 % 256) as u8, 200, 80, 255]);
                    image::Frame::from_parts(
                        solid_rgba(100, 100, px),
                        0,
                        0,
                        Delay::from_numer_denom_ms(50, 1),
                    )
                })
                .collect();
            enc.encode_frames(frames).unwrap();
        }
        buf
    }

    #[test]
    fn sample_decor_frames_caps_at_45_and_durations_in_range() {
        // 80 frame, delay gốc 50ms → step 2, 40 frame, duration 65ms
        // (orig*1.5=75, kẹp 65).
        let frames: Vec<(RgbaImage, u32)> = (0..80)
            .map(|_| (solid_rgba(8, 8, Rgba([1, 2, 3, 255])), 50))
            .collect();
        let (out, durs) = sample_decor_frames(frames);
        assert_eq!(out.len(), 40);
        assert!(durs.iter().all(|d| (35..=65).contains(d)));
        assert_eq!(durs[0], 65);
        // 100 frame → step 3 (round(100/36)=3), 34 frame.
        let frames: Vec<(RgbaImage, u32)> = (0..100)
            .map(|_| (solid_rgba(8, 8, Rgba([1, 2, 3, 255])), 50))
            .collect();
        let (out, _) = sample_decor_frames(frames);
        assert_eq!(out.len(), 34);
        // ≤45 frame → giữ hết, duration ≥35ms.
        let frames: Vec<(RgbaImage, u32)> = (0..10)
            .map(|_| (solid_rgba(8, 8, Rgba([1, 2, 3, 255])), 20))
            .collect();
        let (out, durs) = sample_decor_frames(frames);
        assert_eq!(out.len(), 10);
        assert_eq!(durs[0], 35);
    }

    #[test]
    fn count_webp_frames_counts_anmf() {
        let one = encode_webp(
            &[solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([10, 20, 30, 255]))],
            &[50],
            45,
        )
        .unwrap();
        assert_eq!(count_webp_frames(&one), 0);
        let frames = vec![
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([10, 20, 30, 255])),
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([40, 50, 60, 255])),
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([70, 80, 90, 255])),
        ];
        let anim = encode_webp(&frames, &[50, 50, 50], 45).unwrap();
        assert_eq!(count_webp_frames(&anim), 3);
    }

    #[test]
    fn first_frame_webp_lay_dung_frame_dau_dang_tinh() {
        // WebP động 3 frame → frame đầu encode lại thành WebP TĨNH
        // (0 chunk ANMF), đúng kích thước canvas, giữ màu frame đầu.
        let frames = vec![
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([10, 20, 30, 255])),
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([40, 50, 60, 255])),
            solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([70, 80, 90, 255])),
        ];
        let anim = encode_webp(&frames, &[50, 50, 50], 45).unwrap();
        assert_eq!(count_webp_frames(&anim), 3);
        let still = first_frame_webp(&anim).unwrap();
        assert_eq!(count_webp_frames(&still), 0);
        let (img, animated) = decode_first_frame(&still).unwrap();
        assert!(!animated);
        assert_eq!(img.dimensions(), (CANVAS_SIZE, CANVAS_SIZE));
        // WebP là lossy (quality 45) nên màu decode lệch ±vài đơn
        // vị so với gốc — chỉ kiểm tra gần đúng, không bằng tuyệt đối.
        let px = img.get_pixel(0, 0);
        assert_eq!(px[3], 255);
        for (i, want) in [10u8, 20, 30].iter().enumerate() {
            assert!(
                (px[i] as i16 - *want as i16).abs() <= 5,
                "kênh {i}: có {} muốn {want}",
                px[i]
            );
        }
        // WebP tĩnh sẵn có → frame đầu là chính nó.
        let one = encode_webp(
            &[solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([10, 20, 30, 255]))],
            &[50],
            45,
        )
        .unwrap();
        let still2 = first_frame_webp(&one).unwrap();
        assert_eq!(count_webp_frames(&still2), 0);
        assert!(first_frame_webp(&[0u8; 5]).is_err());
    }

    #[test]
    fn static_source_with_apng_decor_is_animated_and_transparent() {
        // Nguồn tĩnh (PNG đỏ) + khung APNG 6 frame → output WebP động
        // thật (>1 frame ANMF), góc trong suốt (không nền trắng/đen).
        let source = png_bytes(&solid_rgba(400, 300, Rgba([220, 30, 30, 255])));
        let frame = apng_bytes(6, 50);
        let out = compose_sticker(&source, &frame, 901, None, None).unwrap();
        assert!(out.animated, "output phải động (khung APNG)");
        assert!(out.frame_count > 1, "frame_count={}", out.frame_count);
        assert_eq!(count_webp_frames(&out.bytes), out.frame_count);
        assert!(out.durations_ms.iter().all(|d| (35..=65).contains(d)));
        assert!(out.size <= MAX_OUTPUT_BYTES);
        // Decode lại output, kiểm tra 4 góc trong suốt.
        let decoded = decode_frames(&out.bytes).unwrap();
        assert!(!decoded.is_empty());
        let first = &decoded[0].0;
        assert_eq!(first.dimensions(), (CANVAS_SIZE, CANVAS_SIZE));
        for (x, y) in [(0, 0), (287, 0), (0, 287), (287, 287)] {
            assert_eq!(
                first.get_pixel(x, y)[3],
                0,
                "góc ({x},{y}) phải trong suốt, alpha={}",
                first.get_pixel(x, y)[3]
            );
        }
        // Giữa ảnh (trong vòng tròn avatar) phải có màu (không rỗng).
        assert_ne!(first.get_pixel(144, 144)[3], 0);
    }

    #[test]
    fn compose_keeps_decor_outside_avatar_circle() {
        // Hoi quy loi user bao 2026-11-28: sticker ve khong co hieu ung
        // khung. Khung that co hoạ tiết NGOAI vong tron avatar (vien
        // quanh mep canvas) — output phai giu nguyen cac pixel do.
        let source = png_bytes(&solid_rgba(400, 300, Rgba([220, 30, 30, 255])));
        let frame = apng_ring_bytes(6, 50);
        let out = compose_sticker(&source, &frame, 906, None, None).unwrap();
        assert!(out.animated);
        let decoded = decode_frames(&out.bytes).unwrap();
        let first = &decoded[0].0;
        // Goc canvas thuoc vien khung -> KHONG trong suot (khung de len).
        assert_ne!(first.get_pixel(0, 0)[3], 0);
        assert_ne!(first.get_pixel(287, 287)[3], 0);
        // Dem pixel khung nhin thay duoc NGOAI vong tron avatar.
        let mut outside = 0u32;
        for y in 0..CANVAS_SIZE {
            for x in 0..CANVAS_SIZE {
                let d = ((x as f32 - 144.0).powi(2) + (y as f32 - 144.0).powi(2)).sqrt();
                if d > 125.0 && first.get_pixel(x, y)[3] > 30 {
                    outside += 1;
                }
            }
        }
        assert!(
            outside > 1000,
            "khung ngoai vong tron phai con, chi co {outside} px"
        );
        // Giua anh van la avatar do (WebP lossy nen chi kiem tra gan dung).
        let c = first.get_pixel(144, 144);
        assert!(
            c[0] > 180 && c[1] < 80 && c[2] < 80 && c[3] == 255,
            "giua anh phai la avatar do, co {:?}",
            c.0
        );
    }

    #[test]
    fn decor_frame_is_usable_rejects_blank_png() {
        // PNG trong suot hoan toan (khung tai do/ghi nham) -> false.
        let blank = png_bytes(&solid_rgba(64, 64, Rgba([0, 0, 0, 0])));
        assert!(!decor_frame_is_usable(&blank));
        // PNG co pixel nhin thay duoc -> true.
        let vis = png_bytes(&solid_rgba(64, 64, Rgba([200, 30, 30, 255])));
        assert!(decor_frame_is_usable(&vis));
        // Rac khong phai PNG -> false.
        assert!(!decor_frame_is_usable(&[0xABu8; 200]));
        assert!(!decor_frame_is_usable(&[]));
    }

    #[test]
    fn compose_blank_decor_frame_errors() {
        // Khung trang khong duoc dua vao cache hay ghep ra sticker
        // khong co hieu ung — phai bao loi ro de router tai lai.
        let source = png_bytes(&solid_rgba(200, 200, Rgba([30, 200, 90, 255])));
        let blank = png_bytes(&solid_rgba(
            CANVAS_SIZE,
            CANVAS_SIZE,
            Rgba([0, 0, 0, 0]),
        ));
        assert!(matches!(
            compose_sticker(&source, &blank, 907, None, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
    }

    #[test]
    fn animated_gif_source_keeps_animation() {
        // Số frame output theo KHUNG (Python lặp theo frame khung,
        // avatar quay vòng): khung APNG 6 frame + nguồn GIF 3 frame
        // → 6 frame động.
        let source = gif_bytes(3);
        let frame = apng_bytes(6, 50);
        let out = compose_sticker(&source, &frame, 902, None, None).unwrap();
        assert!(out.animated);
        assert_eq!(out.frame_count, 6);
        assert_eq!(count_webp_frames(&out.bytes), 6);
    }

    /// Có ffmpeg không (test video bỏ qua nếu thiếu — môi trường
    /// không có ffmpeg vẫn chạy được test còn lại).
    fn ffmpeg_available() -> bool {
        std::process::Command::new(ffmpeg_bin())
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Dựng video MP4 `n` frame 200x200, 10fps, mỗi frame 1 màu đặc
    /// (R = i*40 % 256). Trả (thư mục tạm, đường dẫn video), hoặc
    /// None khi ffmpeg lỗi. Caller dọn thư mục.
    fn video_file(n: u32) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("stk-vid-test-{stamp}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        for i in 0..n {
            let px = Rgba([(i * 40 % 256) as u8, 200, 80, 255]);
            std::fs::write(
                dir.join(format!("frame-{i:03}.png")),
                png_bytes(&solid_rgba(200, 200, px)),
            )
            .ok()?;
        }
        let out = dir.join("video.mp4");
        let pattern = dir.join("frame-%03d.png");
        let args: Vec<String> = vec![
            "-y".to_string(),
            "-framerate".to_string(),
            "10".to_string(),
            "-i".to_string(),
            pattern.to_string_lossy().to_string(),
            "-c:v".to_string(),
            "libx264".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            out.to_string_lossy().to_string(),
        ];
        let status = std::process::Command::new(ffmpeg_bin())
            .args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        if !status.success() {
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
        Some((dir, out))
    }

    #[test]
    fn extract_video_frames_samples_across_duration() {
        // Video 12 frame / 10fps = 1.2s; trích 6 frame phải trải đều
        // (đầu và cuối khác màu rõ), ffprobe đo đúng ~1.2s.
        if !ffmpeg_available() {
            return;
        }
        let Some((dir, path)) = video_file(12) else {
            return;
        };
        let dur = probe_video_duration(&path);
        assert!(dur.is_some(), "ffprobe phải đo được duration");
        assert!((dur.unwrap() - 1.2).abs() < 0.25, "duration={dur:?}");
        let frames = extract_video_frames(&path, 6).unwrap();
        assert_eq!(frames.len(), 6, "phải trích đúng 6 frame");
        // Màu R frame đầu (i=0 → 0) và frame cuối (i=10 → 144) lệch
        // rõ — H.264 lossy nên chỉ so gần đúng, ngưỡng 20.
        let first = frames[0].get_pixel(100, 100);
        let last = frames[5].get_pixel(100, 100);
        assert!(
            (first[0] as i16 - last[0] as i16).abs() > 20,
            "frame đầu/cuối phải khác màu: đầu={first:?} cuối={last:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn video_source_keeps_motion_in_output() {
        // Hồi quy lỗi user báo 2026-12-02: /stk reply vào video thì
        // video mất hiệu ứng, kết quả tĩnh, chỉ khung động. Video
        // 12 frame màu đổi dần + khung APNG vòng 6 frame → output 6
        // frame, pixel giữa vòng tròn avatar phải đổi màu theo frame
        // (khung vòng không che giữa nên giữa = màu video).
        if !ffmpeg_available() {
            return;
        }
        let Some((dir, path)) = video_file(12) else {
            return;
        };
        let bytes = std::fs::read(&path).unwrap();
        let frame = apng_ring_bytes(6, 50);
        let start = std::time::Instant::now();
        let out = compose_sticker(&bytes, &frame, 910, Some(&path), None).unwrap();
        let elapsed = start.elapsed();
        eprintln!(
            "[stk-vid-test] compose video 12f + decor 6f: {elapsed:?}, frames={}, size={}B",
            out.frame_count, out.size
        );
        assert!(out.animated, "output phải động");
        assert_eq!(out.frame_count, 6, "frame output theo khung");
        assert_eq!(count_webp_frames(&out.bytes), 6);
        let decoded = decode_frames(&out.bytes).unwrap();
        assert_eq!(decoded.len(), 6);
        let centers: Vec<[u8; 3]> = decoded
            .iter()
            .map(|(img, _)| {
                let p = img.get_pixel(144, 144);
                [p[0], p[1], p[2]]
            })
            .collect();
        // Ít nhất 1 cặp frame kề đổi màu R rõ (>20, H.264 + WebP
        // lossy) — video còn chuyển động, không tĩnh như trước fix.
        let moved = centers
            .windows(2)
            .any(|w| (w[0][0] as i16 - w[1][0] as i16).abs() > 20);
        assert!(moved, "video phải giữ chuyển động, centers={centers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn video_extract_failure_returns_ffmpeg_error() {
        // File rác (không phải video) có source_path: trích nhiều
        // frame lỗi + fallback 1 frame lỗi → Err(Ffmpeg), không panic.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir()
            .join(format!("stk-vid-test-bad-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.mp4");
        std::fs::write(&bad, vec![0xABu8; 500]).unwrap();
        let frame = apng_bytes(3, 50);
        let out = compose_sticker(&[0xABu8; 500], &frame, 911, Some(&bad), None);
        assert!(
            matches!(out, Err(StickerCompositeError::Ffmpeg(_))),
            "video rác phải lỗi Ffmpeg, có {out:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn static_source_with_static_decor_stays_static_and_transparent() {
        let source = png_bytes(&solid_rgba(200, 200, Rgba([30, 200, 90, 255])));
        // Khung TINH co pixel nhin thay duoc (o vuong duc 10..30, nam
        // ngoai vong tron avatar) — khung trong suot hoan toan nay bi
        // loai boi rule chong khung trang (xem
        // `compose_blank_decor_frame_errors`), khong dung lam fixture
        // tinh nua.
        let mut decor_img = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
        for y in 10..30 {
            for x in 10..30 {
                decor_img.put_pixel(x, y, Rgba([200, 30, 30, 255]));
            }
        }
        let frame = png_bytes(&decor_img);
        let out = compose_sticker(&source, &frame, 903, None, None).unwrap();
        assert!(!out.animated);
        assert_eq!(out.frame_count, 1);
        let decoded = decode_frames(&out.bytes).unwrap();
        assert_eq!(decoded[0].0.get_pixel(0, 0)[3], 0);
        assert_ne!(decoded[0].0.get_pixel(144, 144)[3], 0);
    }

    #[test]
    fn compose_gif_animated_decor_keeps_motion() {
        // Nguồn tĩnh + khung APNG 6 frame → GIF động 6 frame, header
        // GIF89a, decode lại được đủ 6 frame 288x288, ≤480 KiB.
        let source = png_bytes(&solid_rgba(400, 300, Rgba([220, 30, 30, 255])));
        let frame = apng_bytes(6, 50);
        let out = compose_gif(&source, &frame, 911, None).unwrap();
        assert!(out.animated);
        assert_eq!(out.frame_count, 6);
        assert!(out.bytes.starts_with(b"GIF89a") || out.bytes.starts_with(b"GIF87a"));
        assert!(out.size <= MAX_OUTPUT_BYTES);
        assert_eq!((out.width, out.height), (CANVAS_SIZE, CANVAS_SIZE));
        let decoded = decode_frames(&out.bytes).unwrap();
        assert_eq!(decoded.len(), 6);
        assert_eq!(decoded[0].0.dimensions(), (CANVAS_SIZE, CANVAS_SIZE));
        assert_eq!(decoded[0].0.get_pixel(0, 0)[3], 0, "góc phải trong suốt");
        assert_ne!(decoded[0].0.get_pixel(144, 144)[3], 0);
    }

    #[test]
    fn compose_gif_static_source_and_decor_is_one_frame() {
        // Nguồn tĩnh + khung tĩnh → GIF 1 frame vẫn hợp lệ.
        let source = png_bytes(&solid_rgba(200, 200, Rgba([30, 200, 90, 255])));
        let mut decor_img = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
        for y in 10..30 {
            for x in 10..30 {
                decor_img.put_pixel(x, y, Rgba([200, 30, 30, 255]));
            }
        }
        let frame = png_bytes(&decor_img);
        let out = compose_gif(&source, &frame, 912, None).unwrap();
        assert!(!out.animated);
        assert_eq!(out.frame_count, 1);
        let decoded = decode_frames(&out.bytes).unwrap();
        assert_eq!(decoded.len(), 1);
    }

    #[test]
    fn compose_gif_animated_source_keeps_motion() {
        // Nguồn GIF 3 frame + khung APNG 6 frame → GIF 6 frame (số
        // frame theo khung, avatar quay vòng như WebP).
        let source = gif_bytes(3);
        let frame = apng_bytes(6, 50);
        let out = compose_gif(&source, &frame, 913, None).unwrap();
        assert!(out.animated);
        assert_eq!(out.frame_count, 6);
        assert_eq!(decode_frames(&out.bytes).unwrap().len(), 6);
    }

    #[test]
    fn compose_gif_invalid_inputs_error() {
        let good = png_bytes(&solid_rgba(64, 64, Rgba([1, 1, 1, 255])));
        assert!(matches!(
            compose_gif(&[], &good, 914, None),
            Err(StickerCompositeError::InvalidSource(_))
        ));
        assert!(matches!(
            compose_gif(&good, &[], 914, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        // WebP và GIF từ cùng input phải khớp số frame (không lệch
        // pipeline): khung APNG 6 frame → cả 2 đều 6 frame.
        let source = png_bytes(&solid_rgba(400, 300, Rgba([220, 30, 30, 255])));
        let frame = apng_bytes(6, 50);
        let webp = compose_sticker(&source, &frame, 915, None, None).unwrap();
        let gif = compose_gif(&source, &frame, 915, None).unwrap();
        assert_eq!(webp.frame_count, gif.frame_count);
    }

    #[test]
    fn invalid_inputs_return_clear_errors() {
        let good = png_bytes(&solid_rgba(64, 64, Rgba([1, 1, 1, 255])));
        assert!(matches!(
            compose_sticker(&[], &good, 904, None, None),
            Err(StickerCompositeError::InvalidSource(_))
        ));
        assert!(matches!(
            compose_sticker(&good, &[], 904, None, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        assert!(matches!(
            compose_sticker(&good, &[0u8; 5], 904, None, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        let huge = vec![0u8; MAX_FRAME_BYTES + 1];
        assert!(matches!(
            compose_sticker(&good, &huge, 904, None, None),
            Err(StickerCompositeError::FrameTooLarge(_))
        ));
    }

    #[test]
    fn decor_frame_cache_returns_same_entry() {
        let frame = apng_bytes(3, 50);
        let a = get_decor_frames(905, &frame).unwrap();
        let b = get_decor_frames(905, &frame).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(a.0.len(), 3);
    }

    #[test]
    fn first_frame_png_lay_dung_frame_dau_va_giu_trong_suot() {
        // APNG 6 frame (frame đầu màu khác các frame sau) → PNG xem
        // trước là đúng frame đầu, 288x288, góc trong suốt.
        let apng = apng_bytes(6, 50);
        let (first, animated) = decode_first_frame(&apng).unwrap();
        assert!(animated, "APNG phải báo động");
        assert_eq!(first.get_pixel(144, 144).0, [0, 120, 200, 255]);
        let png = first_frame_png(&apng).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let decoded = decode_frames(&png).unwrap();
        assert_eq!(decoded.len(), 1);
        let (img, _) = &decoded[0];
        assert_eq!(img.dimensions(), (CANVAS_SIZE, CANVAS_SIZE));
        assert_eq!(img.get_pixel(0, 0)[3], 0, "góc phải trong suốt");
        // Ô giữa frame đầu có màu (i=0 → R=0, G=120, B=200).
        assert_eq!(img.get_pixel(144, 144).0, [0, 120, 200, 255]);
        // PNG tĩnh cũng lấy được frame đầu y hệt.
        let still = png_bytes(&solid_rgba(100, 80, Rgba([9, 8, 7, 255])));
        let png2 = first_frame_png(&still).unwrap();
        let d2 = decode_frames(&png2).unwrap();
        assert_eq!(d2[0].0.dimensions(), (100, 80));
        assert!(first_frame_png(&[0u8; 5]).is_err());
        assert!(first_frame_png(&[]).is_err());
    }

    #[test]
    fn hue_shift_doi_mau_giu_alpha_va_xam_duoc_colorize() {
        // Đỏ (255,0,0) shift 120° → xanh lá; shift 0° → y hệt;
        // pixel trong suốt không đổi; pixel xám/đen/trắng thì
        // COLORIZE (không còn giữ nguyên như hue-shift thuần).
        let mut img = RgbaImage::new(5, 1);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([128, 128, 128, 255]));
        img.put_pixel(2, 0, Rgba([10, 20, 30, 0]));
        img.put_pixel(3, 0, Rgba([0, 0, 0, 255]));
        img.put_pixel(4, 0, Rgba([255, 255, 255, 255]));
        let shifted = hue_shift_image(&img, 120.0);
        let p0 = shifted.get_pixel(0, 0).0;
        assert!(
            p0[1] > 200 && p0[0] < 55 && p0[2] < 55,
            "đỏ +120° phải thành xanh lá, got {p0:?}"
        );
        // Xám giữa +120° → xanh lá bão hòa vừa (~51,204,51).
        let p1 = shifted.get_pixel(1, 0).0;
        assert!(
            p1[1] > 150 && p1[0] < 100 && p1[2] < 100,
            "xám +120° phải colorize thành xanh lá, got {p1:?}"
        );
        assert_eq!(shifted.get_pixel(2, 0).0, [10, 20, 30, 0]);
        // Đen +120° → xanh đậm thấy rõ (~26,102,26), không còn đen.
        let p3 = shifted.get_pixel(3, 0).0;
        assert!(
            p3[1] > 50 && p3[1] > p3[0] && p3[1] > p3[2],
            "đen +120° phải lên xanh đậm thấy rõ, got {p3:?}"
        );
        // Trắng +120° → xanh nhạt thấy rõ (~153,230,153).
        let p4 = shifted.get_pixel(4, 0).0;
        assert!(
            p4[1] > 200 && p4[0] > 100 && p4[0] < 200,
            "trắng +120° phải lên xanh nhạt thấy rõ, got {p4:?}"
        );
        let same = hue_shift_image(&img, 0.0);
        assert_eq!(same.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(same.get_pixel(1, 0).0, [128, 128, 128, 255]);
        // Góc random nằm trong [60, 300] — đủ xa màu gốc.
        for _ in 0..50 {
            let d = random_recolor_shift_degrees();
            assert!((60.0..=300.0).contains(&d), "góc {d} ngoài [60,300]");
        }
    }

    #[test]
    fn hue_shift_colorize_khung_toan_xam_doi_mau_ro() {
        // Hồi quy lỗi live 2026-12-03: khung toàn xám/đen/trắng sau
        // recolor phải đổi màu RÕ — trung bình chênh lệch kênh màu
        // trước/sau > 40, alpha giữ nguyên từng pixel.
        let grays: [[u8; 4]; 8] = [
            [0, 0, 0, 255],
            [64, 64, 64, 255],
            [128, 128, 128, 255],
            [200, 200, 200, 255],
            [255, 255, 255, 255],
            [90, 90, 90, 128],
            [160, 160, 160, 200],
            [30, 30, 30, 255],
        ];
        let mut img = RgbaImage::new(4, 2);
        for (i, px) in grays.iter().enumerate() {
            img.put_pixel((i % 4) as u32, (i / 4) as u32, Rgba(*px));
        }
        let shifted = hue_shift_image(&img, 120.0);
        let mut total_diff: u32 = 0;
        let mut n: u32 = 0;
        for (p0, p1) in img.pixels().zip(shifted.pixels()) {
            assert_eq!(p0[3], p1[3], "colorize phải giữ alpha, got {p0:?} -> {p1:?}");
            for c in 0..3 {
                total_diff += (p0[c] as i32 - p1[c] as i32).unsigned_abs();
            }
            n += 1;
        }
        let mean = total_diff as f32 / (n * 3) as f32;
        assert!(
            mean > 40.0,
            "khung toàn xám sau recolor phải đổi màu rõ, mean diff {mean}"
        );
    }

    #[test]
    fn compose_duo_source_ghep_2_avatar_nua_trai_phai() {
        let a = png_bytes(&solid_rgba(100, 100, Rgba([220, 30, 30, 255])));
        let b = png_bytes(&solid_rgba(100, 100, Rgba([30, 30, 220, 255])));
        let duo = compose_duo_source(&a, &b);
        let (img, _) = decode_first_frame(&duo).unwrap();
        assert_eq!(img.dimensions(), (240, 240));
        // Nửa trái đỏ, nửa phải xanh (điểm giữa mỗi nửa, tránh biên).
        let left = img.get_pixel(60, 120).0;
        let right = img.get_pixel(180, 120).0;
        assert!(left[0] > 150 && left[2] < 100, "nửa trái phải đỏ, got {left:?}");
        assert!(
            right[2] > 150 && right[0] < 100,
            "nửa phải phải xanh, got {right:?}"
        );
        // Avatar lỗi → nửa xám, không fail, vẫn 240x240.
        let duo2 = compose_duo_source(&[], &b);
        let (img2, _) = decode_first_frame(&duo2).unwrap();
        assert_eq!(img2.dimensions(), (240, 240));
        assert_eq!(img2.get_pixel(60, 120).0, [0x88, 0x88, 0x88, 255]);
    }

    #[test]
    fn compose_sticker_recolor_doi_mau_khung_giu_so_frame() {
        // Khung APNG (frame đầu xanh dương 0,120,200) + nguồn tĩnh:
        // recolor 120° → điểm giữa khung thành đỏ-tím (~200,0,120),
        // số frame + kích thước giữ nguyên, bytes khác hẳn.
        let source = png_bytes(&solid_rgba(400, 300, Rgba([30, 30, 220, 255])));
        let frame = apng_bytes(6, 50);
        let plain = compose_sticker(&source, &frame, 901, None, None).unwrap();
        let recolored = compose_sticker(&source, &frame, 901, None, Some(120.0)).unwrap();
        assert_ne!(plain.bytes, recolored.bytes, "recolor phải đổi bytes output");
        assert_eq!(recolored.frame_count, plain.frame_count);
        assert_eq!((recolored.width, recolored.height), (288, 288));
        let (img_plain, _) = decode_first_frame(&plain.bytes).unwrap();
        let (img_re, _) = decode_first_frame(&recolored.bytes).unwrap();
        let c0 = img_plain.get_pixel(144, 144).0;
        let c1 = img_re.get_pixel(144, 144).0;
        assert!(
            c0[2] > 120 && c0[0] < 120,
            "gốc giữa khung phải xanh dương, got {c0:?}"
        );
        assert!(
            c1[0] > 120 && c1[2] > 60 && c1[1] < 120,
            "recolor +120° giữa khung phải đỏ-tím, got {c1:?}"
        );
    }

    // ---------- /stk nhay ----------

    fn decode_gif_frames(bytes: &[u8]) -> Vec<(RgbaImage, u32)> {
        let dec = GifDecoder::new(Cursor::new(bytes)).unwrap();
        dec.into_frames()
            .collect_frames()
            .unwrap()
            .into_iter()
            .map(|f| {
                let d = delay_ms(f.delay());
                (f.into_buffer(), d)
            })
            .collect()
    }

    #[test]
    fn nhay_pulse_bat_dau_ket_thuc_o_goc_va_giua_vong_phong_to_nhat() {
        let (s0, a0) = nhay_pulse(0, NHAY_FRAME_COUNT);
        assert!((s0 - 1.0).abs() < 1e-6);
        assert!((a0 - 1.0).abs() < 1e-6);
        let (s8, a8) = nhay_pulse(8, NHAY_FRAME_COUNT);
        assert!((s8 - NHAY_MAX_SCALE).abs() < 1e-6);
        assert!((a8 - NHAY_MIN_ALPHA).abs() < 1e-6);
        // Mọi frame trong [1.0, 1.08] / [0.90, 1.0]; frame cuối gần
        // về gốc để vòng lặp liền mạch.
        for i in 0..NHAY_FRAME_COUNT {
            let (s, a) = nhay_pulse(i, NHAY_FRAME_COUNT);
            assert!((1.0..=NHAY_MAX_SCALE).contains(&s), "frame {i}: scale {s}");
            assert!((NHAY_MIN_ALPHA..=1.0).contains(&a), "frame {i}: alpha {a}");
        }
        let (s15, _) = nhay_pulse(15, NHAY_FRAME_COUNT);
        assert!(s15 < 1.01, "frame cuối phải gần về gốc, got {s15}");
    }

    #[test]
    fn compose_nhay_gif_khung_tinh_nguon_tinh_ra_gif_16_frame() {
        // Khung tĩnh: viền 10px (như khung Discord thật); nguồn tĩnh.
        let frame = apng_ring_bytes(1, 50);
        let source = png_bytes(&solid_rgba(100, 100, Rgba([200, 30, 40, 255])));
        let gif = compose_nhay_gif(&source, &frame, 916, None).unwrap();
        assert!(gif.bytes.starts_with(b"GIF89a"), "phải là GIF89a");
        assert_eq!(gif.frame_count, NHAY_FRAME_COUNT);
        assert_eq!(gif.frame_delay_ms, NHAY_FRAME_DELAY_MS);
        assert_eq!(gif.loop_ms, 1600, "vòng lặp 16 × 100ms = 1.6s");
        assert_eq!((gif.width, gif.height), (CANVAS_SIZE, CANVAS_SIZE));
        assert!(gif.size <= MAX_OUTPUT_BYTES, "GIF {}B vượt 480 KiB", gif.size);
        eprintln!("[stk-nhay-test] gif tinh: {}B, {} frame, loop {}ms", gif.size, gif.frame_count, gif.loop_ms);
        // Decode lại: đủ 16 frame 288x288, delay 100ms; nhịp nhay
        // thấy được (frame giữa vòng khác frame đầu).
        let decoded = decode_gif_frames(&gif.bytes);
        assert_eq!(decoded.len(), NHAY_FRAME_COUNT);
        assert!(decoded.iter().all(|(img, _)| img.dimensions() == (CANVAS_SIZE, CANVAS_SIZE)));
        assert!(decoded.iter().all(|(_, d)| *d == 100));
        assert_ne!(
            decoded[0].0.as_raw(),
            decoded[8].0.as_raw(),
            "frame giữa vòng phải khác frame đầu (khung đã phóng to)"
        );
        // Viền khung phải còn nhìn thấy ở góc (khung viền 10px đè lên
        // góc canvas nên góc KHÔNG trong suốt), còn điểm ngoài vòng
        // tròn avatar và ngoài viền khung phải trong suốt (GIF giữ
        // được alpha 0 như sticker WebP).
        assert_ne!(decoded[0].0.get_pixel(0, 0)[3], 0, "viền khung phải phủ góc");
        assert_eq!(
            decoded[0].0.get_pixel(20, 20)[3],
            0,
            "điểm ngoài vòng tròn + ngoài viền phải trong suốt"
        );
    }

    #[test]
    fn compose_nhay_gif_khung_apng_giu_chuyen_dong_goc() {
        // Khung APNG 6 frame + nguồn tĩnh → GIF vẫn 16 frame, vừa
        // giữ chuyển động gốc của khung vừa thêm nhịp nhay.
        let frame = apng_ring_bytes(6, 50);
        let source = png_bytes(&solid_rgba(100, 100, Rgba([30, 200, 40, 255])));
        let gif = compose_nhay_gif(&source, &frame, 917, None).unwrap();
        assert_eq!(gif.frame_count, NHAY_FRAME_COUNT);
        assert_eq!(gif.loop_ms, 1600);
        assert!(gif.size <= MAX_OUTPUT_BYTES, "GIF {}B vượt 480 KiB", gif.size);
        eprintln!("[stk-nhay-test] gif khung APNG: {}B, {} frame", gif.size, gif.frame_count);
        let decoded = decode_gif_frames(&gif.bytes);
        assert_eq!(decoded.len(), NHAY_FRAME_COUNT);
        assert_ne!(decoded[0].0.as_raw(), decoded[1].0.as_raw());
    }

    #[test]
    fn compose_nhay_gif_nguon_gif_dong_quay_vong_duoc() {
        // Nguồn GIF 3 frame + khung tĩnh → GIF nhay 16 frame.
        let frame = apng_ring_bytes(1, 50);
        let source = gif_bytes(3);
        let gif = compose_nhay_gif(&source, &frame, 918, None).unwrap();
        assert_eq!(gif.frame_count, NHAY_FRAME_COUNT);
        assert!(gif.size <= MAX_OUTPUT_BYTES, "GIF {}B vượt 480 KiB", gif.size);
        let decoded = decode_gif_frames(&gif.bytes);
        assert_eq!(decoded.len(), NHAY_FRAME_COUNT);
    }

    #[test]
    fn compose_nhay_gif_loi_dau_vao_ro_rang() {
        let good = png_bytes(&solid_rgba(64, 64, Rgba([1, 1, 1, 255])));
        assert!(matches!(
            compose_nhay_gif(&[], &good, 919, None),
            Err(StickerCompositeError::InvalidSource(_))
        ));
        assert!(matches!(
            compose_nhay_gif(&good, &[], 919, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        assert!(matches!(
            compose_nhay_gif(&good, &[0u8; 5], 919, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
    }

    /// Khung chỉ có 1 ô vuông đỏ ở 1 góc — dùng để kiểm tra xoay
    /// di chuyển họa tiết đúng hướng (không dùng khung thật).
    fn corner_square_frame() -> RgbaImage {
        let mut frame = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
        for y in 10..60 {
            for x in 10..60 {
                frame.put_pixel(x, y, Rgba([220, 30, 30, 255]));
            }
        }
        frame
    }

    #[test]
    fn transform_decor_frame_to_nho_doi_kich_thuoc_that() {
        assert!((STK_SCALE_TO - 1.25).abs() < f32::EPSILON);
        assert!((STK_SCALE_NHO - 0.8).abs() < f32::EPSILON);
        // Thu nhỏ 0.8: khung đặc 288 → còn 230, căn giữa — 4 góc
        // canvas hở ra trong suốt, giữa vẫn đặc.
        let solid = solid_rgba(CANVAS_SIZE, CANVAS_SIZE, Rgba([220, 30, 30, 255]));
        let small = transform_decor_frame(&solid, DecorTransform::scale(STK_SCALE_NHO));
        assert_eq!(small.get_pixel(0, 0)[3], 0);
        assert_eq!(small.get_pixel(287, 287)[3], 0);
        assert_eq!(small.get_pixel(144, 144)[3], 255);
        // Phóng to 1.25: ô vuông đỏ giữa (100x100) nở thành 125x125
        // — điểm ngoài ô gốc nhưng trong ô mới thành đặc, điểm xa
        // hơn vẫn trong suốt.
        let mut frame = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
        for y in 94..194 {
            for x in 94..194 {
                frame.put_pixel(x, y, Rgba([220, 30, 30, 255]));
            }
        }
        let big = transform_decor_frame(&frame, DecorTransform::scale(STK_SCALE_TO));
        assert_eq!(big.get_pixel(200, 144)[3], 255);
        assert_eq!(big.get_pixel(70, 144)[3], 0);
        assert_eq!(big.get_pixel(144, 144)[3], 255);
        // Identity → khung gốc, không đổi pixel nào.
        let same = transform_decor_frame(&solid, DecorTransform::scale(1.0));
        assert_eq!(same.as_raw(), solid.as_raw());
    }

    #[test]
    fn transform_decor_frame_xoay_quanh_tam_giu_alpha() {
        // Ô vuông góc trên-trái xoay 90° chiều kim đồng hồ → góc
        // trên-phải; xoay -90° → góc dưới-trái; 180° → dưới-phải.
        let frame = corner_square_frame();
        let cw = transform_decor_frame(&frame, DecorTransform::rotate(90.0));
        assert_eq!(*cw.get_pixel(250, 35), Rgba([220, 30, 30, 255]));
        assert_eq!(cw.get_pixel(35, 35)[3], 0);
        let ccw = transform_decor_frame(&frame, DecorTransform::rotate(-90.0));
        assert_eq!(*ccw.get_pixel(35, 250), Rgba([220, 30, 30, 255]));
        assert_eq!(ccw.get_pixel(35, 35)[3], 0);
        let half = transform_decor_frame(&frame, DecorTransform::rotate(180.0));
        assert_eq!(*half.get_pixel(250, 250), Rgba([220, 30, 30, 255]));
        assert_eq!(half.get_pixel(35, 35)[3], 0);
        // Xoay 0° = giữ nguyên; khung trong suốt xoay vẫn trong suốt.
        let same = transform_decor_frame(&frame, DecorTransform::rotate(0.0));
        assert_eq!(same.as_raw(), frame.as_raw());
        let blank = RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE);
        let spun = transform_decor_frame(&blank, DecorTransform::rotate(45.0));
        assert!(spun.pixels().all(|p| p[3] == 0));
    }

    #[test]
    fn compose_sticker_with_transform_to_nho_xoay_doi_output_that() {
        // Nguồn trong suốt + khung đặc đỏ: `/stk nhỏ` → 4 góc output
        // trong suốt (khung thu nhỏ, hở viền); không transform thì
        // góc đặc đỏ. `/stk xoay` khung góc → họa tiết đổi góc thật.
        let source = png_bytes(&RgbaImage::new(CANVAS_SIZE, CANVAS_SIZE));
        let solid_frame = png_bytes(&solid_rgba(
            CANVAS_SIZE,
            CANVAS_SIZE,
            Rgba([220, 30, 30, 255]),
        ));
        let plain = compose_sticker(&source, &solid_frame, 921, None, None).unwrap();
        let first_plain = decode_frames(&plain.bytes).unwrap().into_iter().next().unwrap().0;
        assert_ne!(first_plain.get_pixel(0, 0)[3], 0);
        let small = compose_sticker_with_transform(
            &source,
            &solid_frame,
            922,
            None,
            None,
            Some(DecorTransform::scale(STK_SCALE_NHO)),
        )
        .unwrap();
        let first_small = decode_frames(&small.bytes).unwrap().into_iter().next().unwrap().0;
        assert_eq!(first_small.get_pixel(0, 0)[3], 0);
        assert_ne!(first_small.get_pixel(144, 144)[3], 0);
        let corner_frame = png_bytes(&corner_square_frame());
        let spun = compose_sticker_with_transform(
            &source,
            &corner_frame,
            923,
            None,
            None,
            Some(DecorTransform::rotate(90.0)),
        )
        .unwrap();
        let first_spun = decode_frames(&spun.bytes).unwrap().into_iter().next().unwrap().0;
        // WebP lossy nên chỉ kiểm tra alpha (đặc/không đặc), không
        // kiểm tra màu tuyệt đối.
        assert_ne!(first_spun.get_pixel(250, 35)[3], 0);
        assert_eq!(first_spun.get_pixel(35, 35)[3], 0);
    }
}
