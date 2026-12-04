// canvas — vẽ card: menu/card/stats/jobs/welcome (hình y hệt bản JS).
//   render.rs / theme.rs — port thiết kế MỚI Aurora Cyber
//   (core/canvas/{brandTheme,theme,menu,vip,music,welcome,settings}.js).
//   ui_core    — helper UI/text (từ ui-core cũ): styled text Zalo + danh sách
//                nhạc. ui-core không phải Canvas thuần, nhưng là helper UI
//                dùng chung cho phần hiển thị nên đặt ở đây là hợp lý nhất;
//                chưa có crate ui riêng.
// Binary `canvas-render` (src/bin/) giữ giao diện stdin JSON -> PNG stdout
// để card/menu/upt/bridge vẫn spawn được tạm thời; phase sau gọi
// render_png() in-process (xem docs/ARCHITECTURE.md mục Hiệu năng).

pub mod avatar_cache;
pub mod getqr;
pub mod menu_icons;
pub mod menu_style;
pub mod mono_fonts;
pub mod mybank;
pub mod mybank_assets;
pub mod profile_card;
pub mod render;
pub mod render_semaphore;
pub mod style_picker;
pub mod theme;
pub mod tutien;
pub mod tutien_assets;
pub mod ui_core;
pub mod unified;

/// Vẽ theo spec JSON, trả PNG bytes — đường gọi in-process cho phase sau.
pub fn render_png(spec: &serde_json::Value) -> Result<Vec<u8>, String> {
    render::dispatch(spec)
}

/// Vẽ theo spec JSON, trả JPEG bytes (nhỏ hơn PNG 10-20x để upload Zalo < 1s).
pub fn render_jpeg(spec: &serde_json::Value) -> Result<Vec<u8>, String> {
    render::dispatch_jpeg(spec)
}

/// Vẽ thẻ media-card động cho /gif, trả bytes GIF (không phải PNG).
/// `gif_path` là file GIF gốc đã tải về (xem `render::render_media_gif`).
pub fn render_media_gif(
    spec: &serde_json::Value,
    gif_path: &std::path::Path,
) -> Result<Vec<u8>, String> {
    render::render_media_gif(spec, gif_path)
}
