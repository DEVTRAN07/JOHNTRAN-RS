// Xử lý ảnh — tách từ binary image-proc cũ (phần logic thuần;
// phần main đọc argv giữ ở src/bin/image-proc.rs).
// process() giữ nguyên hành vi cũ, chỉ đổi fail() (exit process)
// thành Result để dùng được in-process.

use image::imageops::{crop_imm, FilterType, resize, thumbnail};
use image::GenericImageView;
use serde::Deserialize;
use std::io::Cursor;

#[derive(Deserialize)]
pub struct Spec {
    pub op: String,
    pub w: Option<u32>,
    pub h: Option<u32>,
    pub size: Option<u32>,
    pub x: Option<u32>,
    pub y: Option<u32>,
}

pub fn round_clip(img: image::DynamicImage, size: u32) -> image::DynamicImage {
    let mut out = img.to_rgba8();
    let c = size as f32 / 2.0;
    let r2 = c * c;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            if dx * dx + dy * dy > r2 {
                out.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }
    image::DynamicImage::ImageRgba8(out)
}

pub fn cover_fit(img: &image::DynamicImage, size: u32) -> image::DynamicImage {
    let (w, h) = img.dimensions();
    let scale = f32::max(size as f32 / w as f32, size as f32 / h as f32);
    let nw = (w as f32 * scale) as u32;
    let nh = (h as f32 * scale) as u32;
    let resized = resize(img, nw, nh, FilterType::Triangle);
    let x = nw.saturating_sub(size) / 2;
    let y = nh.saturating_sub(size) / 2;
    crop_imm(&resized, x, y, size, size).to_image().into()
}

fn req(v: Option<u32>, what: &str) -> Result<u32, String> {
    v.ok_or_else(|| format!("missing required field: {what}"))
}

/// Chạy một op trên file ảnh, trả PNG bytes. Lỗi trả Err(String)
/// (bản binary cũ in lỗi ra stderr rồi exit(1) — giữ nguyên ở bin).
pub fn process(path: &str, spec_json: &str) -> Result<Vec<u8>, String> {
    let spec: Spec = serde_json::from_str(spec_json)
        .map_err(|e| format!("invalid json spec: {e}"))?;
    let img = image::open(path)
        .map_err(|e| format!("cannot open image {path}: {e}"))?;
    let out = match spec.op.as_str() {
        "resize" => {
            let w = req(spec.w, "w")?;
            let h = req(spec.h, "h")?;
            image::DynamicImage::ImageRgba8(thumbnail(&img, w, h))
        }
        "round" => {
            let size = req(spec.size, "size")?;
            round_clip(image::DynamicImage::ImageRgba8(thumbnail(&img, size, size)), size)
        }
        "crop" => {
            let x = req(spec.x, "x")?;
            let y = req(spec.y, "y")?;
            let w = req(spec.w, "w")?;
            let h = req(spec.h, "h")?;
            let (iw, ih) = img.dimensions();
            let x = x.min(iw);
            let y = y.min(ih);
            let w = w.min(iw.saturating_sub(x));
            let h = h.min(ih.saturating_sub(y));
            crop_imm(&img, x, y, w, h).to_image().into()
        }
        "to_png" => img,
        "thumbnail" => {
            let size = req(spec.size, "size")?;
            round_clip(cover_fit(&img, size), size)
        }
        op => return Err(format!("unknown op: {op}")),
    };
    let mut buf = Vec::new();
    out.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|e| format!("encode error: {e}"))?;
    Ok(buf)
}
