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
//      frame; video → ffmpeg lấy 1 frame ở 0.5s như Python).
//   3. Avatar: crop vuông giữa → resize 240 → cắt TRÒN (nhân alpha với
//      mask ellipse). Nguồn động thì cắt tròn từng frame.
//   4. Ghép từng frame khung lên frame avatar (avatar quay vòng) trên
//      canvas 288x288 NỀN TRONG SUỐT (RGBA 0,0,0,0), avatar ở (24,24).
//   5. Encode WebP động (`webp::AnimEncoder`, quality 45, loop 0).
//      Số frame output được ĐẾM từ chunk ANMF trong bytes thật, không
//      tin cờ tính sẵn.
//
// Chỉ dùng FFmpeg cho nguồn video (lấy 1 frame). Encode WebP động
// thuần Rust, không qua FFmpeg. Không có thang profile/thang chất
// lượng nhiều mức như JS — chỉ thử lại quality 45 → 30 và hạ nửa số
// frame khi output vượt giới hạn 480 KiB của Zalo.

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, Delay, DynamicImage, ImageReader, RgbaImage};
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
/// Hậu tố watermark Python gắn vào URL sticker sau upload.
pub const STK_WATERMARK: &str = "?Concubiếtbay.concubằngsắt";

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
    /// Lỗi đường FFmpeg (chỉ dùng cho nguồn video: lấy 1 frame).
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

/// Chạy ffmpeg với timeout (kênh + thread chờ, kill khi quá hạn).
fn run_ffmpeg_timeout(args: &[String], timeout_ms: u64) -> Result<(), String> {
    use std::sync::mpsc;
    let (tx, rx) = mpsc::channel();
    let args = args.to_vec();
    std::thread::spawn(move || {
        let res = std::process::Command::new(ffmpeg_bin())
            .args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = tx.send(res);
    });
    match rx.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("ffmpeg thoát với mã {status}")),
        Ok(Err(e)) => Err(format!("không chạy được ffmpeg: {e}")),
        Err(_) => Err("ffmpeg quá 10 giây".to_string()),
    }
}

/// Decode nguồn; không đọc được bằng `image` thì thử ffmpeg lấy 1
/// frame ở 0.5s (Python `process_discord_decor`). Cần đường dẫn file
/// nguồn trên đĩa (`source_path`) cho ffmpeg.
fn decode_source(
    source: &[u8],
    source_path: Option<&Path>,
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

/// Ghép khung Discord vào ảnh/sticker nguồn theo đúng pipeline Python
/// (xem đầu file). `source_path` là file nguồn trên đĩa, chỉ dùng khi
/// nguồn là video (ffmpeg lấy 1 frame). Chạy trong `spawn_blocking`
/// vì decode/resize/encode là CPU nặng.
pub fn compose_sticker(
    source: &[u8],
    frame: &[u8],
    decor_id: u32,
    source_path: Option<&Path>,
) -> Result<CompositedSticker, StickerCompositeError> {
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
    let (decor_frames, durations) = (&decor.0, &decor.1);
    let source_frames = decode_source(source, source_path)?;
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

    // Encode; vượt 480 KiB thì thử lại quality 30, rồi hạ nửa số
    // frame (nhân đôi duration) — vẫn quá thì báo lỗi rõ.
    let mut quality = WEBP_QUALITY;
    let mut frames = composed;
    let mut durs = durations.clone();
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
        let out = compose_sticker(&source, &frame, 901, None).unwrap();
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
        let out = compose_sticker(&source, &frame, 906, None).unwrap();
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
            compose_sticker(&source, &blank, 907, None),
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
        let out = compose_sticker(&source, &frame, 902, None).unwrap();
        assert!(out.animated);
        assert_eq!(out.frame_count, 6);
        assert_eq!(count_webp_frames(&out.bytes), 6);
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
        let out = compose_sticker(&source, &frame, 903, None).unwrap();
        assert!(!out.animated);
        assert_eq!(out.frame_count, 1);
        let decoded = decode_frames(&out.bytes).unwrap();
        assert_eq!(decoded[0].0.get_pixel(0, 0)[3], 0);
        assert_ne!(decoded[0].0.get_pixel(144, 144)[3], 0);
    }

    #[test]
    fn invalid_inputs_return_clear_errors() {
        let good = png_bytes(&solid_rgba(64, 64, Rgba([1, 1, 1, 255])));
        assert!(matches!(
            compose_sticker(&[], &good, 904, None),
            Err(StickerCompositeError::InvalidSource(_))
        ));
        assert!(matches!(
            compose_sticker(&good, &[], 904, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        assert!(matches!(
            compose_sticker(&good, &[0u8; 5], 904, None),
            Err(StickerCompositeError::InvalidFrame(_))
        ));
        let huge = vec![0u8; MAX_FRAME_BYTES + 1];
        assert!(matches!(
            compose_sticker(&good, &huge, 904, None),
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
}
