//! Trang panel HTML/CSS/JS — file tĩnh gốc của panel JS cũ
//! (`docs/panel.html/.css/.v4.css/.js` tại commit `c3e94d38^`), dùng lại
//! nguyên văn, chỉ đổi đường API về `/panel` (xem `panel_old.js`).
//! Bố cục giữ theo panel cũ: sidebar 6 mục + topbar + 6 view, accent
//! vàng #d7b66a. Không gọi CDN ngoài (bot chạy offline trên máy chủ bot).

/// Trang chính của panel (panel cũ).
pub const PAGE: &str = include_str!("panel_old.html");

/// CSS chính của panel cũ.
pub const CSS: &str = include_str!("panel_old.css");

/// CSS v4 của panel cũ.
pub const V4_CSS: &str = include_str!("panel_old.v4.css");

/// JS của panel cũ (đã đổi đường API về `/panel`, xem đầu file).
pub const JS: &str = include_str!("panel_old.js");

/// Trang nhập token — trả khi panel có cấu hình token mà request không
/// kèm token. Lưu token vào sessionStorage (khóa `jt_panel_token` mà
/// panel_old.js đọc) rồi tải lại kèm `?token=`.
pub fn token_page() -> String {
    r#"<!doctype html><html lang="vi"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>JOHNTRAN · Panel — Cần token</title>
<style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0a0f14;color:#eef2f7;font-family:system-ui,sans-serif}
.box{width:min(92vw,380px);padding:28px;border:1px solid rgba(215,182,106,.35);border-radius:14px;background:#101a22}
h1{font-size:17px;margin:0 0 8px}.box p{font-size:12px;color:#8fa3b0;line-height:1.6}
input{width:100%;box-sizing:border-box;height:38px;border-radius:8px;border:1px solid rgba(255,255,255,.2);background:#0a0f14;color:#fff;padding:0 10px;margin:10px 0}
button{width:100%;height:38px;border:0;border-radius:8px;background:#d7b66a;color:#231a05;font-weight:700;cursor:pointer}</style>
</head><body><div class="box"><h1>JOHNTRAN · Panel</h1>
<p>Panel này có đặt token (config.toml → panel.token). Nhập token để mở panel.</p>
<form id="f"><input id="t" type="password" placeholder="Panel token" autocomplete="current-password">
<button type="submit">Mở panel</button></form></div>
<script>document.getElementById('f').onsubmit=function(e){e.preventDefault();
var t=document.getElementById('t').value.trim();if(!t)return;
sessionStorage.setItem('jt_panel_token',t);location.href='/panel?token='+encodeURIComponent(t);};</script>
</body></html>"#
        .to_string()
}
