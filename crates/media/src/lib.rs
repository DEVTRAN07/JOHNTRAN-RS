// media — tải media, tách audio, xử lý ảnh.
// Các handler của lệnh media được gọi in-process qua crates/commands
// và crates/router; router không spawn các binary lệnh cũ theo từng request.
// Các target src/bin/*.rs vẫn được giữ làm CLI/compatibility entry points.
// Các helper dùng chung:
//   http_client — HttpClient có allowlist host + DoH resolver
//   image_proc  — resize/round/crop/thumbnail
//   media       — ffmpeg convert/probe/thumbnail
//   cache       — cache media trên đĩa theo SHA-256 của URL (TTL 24h,
//                 tối đa 500MB) — dùng cho lệnh tải media.

pub mod cache;
pub mod http_client;
pub mod image_proc;
pub mod media;
pub mod sticker_composite;
