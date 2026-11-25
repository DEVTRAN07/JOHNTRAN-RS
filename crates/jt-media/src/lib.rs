// jt-media — tải media, tách audio, xử lý ảnh.
// Các binary cũ (tiktok, getvd, getvoice, getavt, getlink, girl, hon,
// vdgirl, infofb, adc, autodown) giữ nguyên làm src/bin/*.rs để router
// vẫn spawn được bằng tên như cũ (tạm thời — phase sau chuyển dần sang
// gọi in-process, xem docs/ARCHITECTURE.md mục Hiệu năng).
// Các helper có thể dùng chung tách làm module lib:
//   http_client — HttpClient có allowlist host + DoH resolver (từ http-client cũ)
//   image_proc  — resize/round/crop/thumbnail (từ image-proc cũ)
//   media       — ffmpeg convert/probe/thumbnail (từ media cũ)

pub mod http_client;
pub mod image_proc;
pub mod media;
