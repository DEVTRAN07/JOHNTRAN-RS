// jt-media — tải media, tách audio, xử lý ảnh.
// Các binary cũ (tiktok, getvd, getvoice, getavt, getlink, girl, hon,
// vdgirl, infofb, adc, autodown) giữ nguyên làm src/bin/*.rs để router
// vẫn spawn được bằng tên như cũ (tạm thời — phase sau chuyển dần sang
// gọi in-process, xem docs/ARCHITECTURE.md mục Hiệu năng).
// Các helper có thể dùng chung tách làm module lib:
//   http_client — HttpClient có allowlist host + DoH resolver (từ http-client cũ)
//   image_proc  — resize/round/crop/thumbnail (từ image-proc cũ)
//   media       — ffmpeg convert/probe/thumbnail (từ media cũ)
//   cache       — media cache trên đĩa theo SHA-256 của URL (TTL 24h,
//                 tối đa 500MB) — dùng cho /tiktok và các lệnh tải media.

pub mod cache;
pub mod http_client;
pub mod image_proc;
pub mod media;
pub mod sticker_composite;
