//! Builder HTML shell game web (DESIGN.md §5/§7) — shell chung cho cả 5 game.
//!
//! Bản gộp: nền caro-a (header Aurora Flat + pill trạng thái `#conn` +
//! footer 24h) + token nhúng cả 3 chỗ (query `?t=` vẫn có trong URL;
//! `data-token` cho shell tlmn; `window.GAME={name,token}` cho shell tt)
//! + đủ container mọi game dùng: `#app` (tất cả), `#toast` (tất cả),
//! `#conn` (caro), `#wallet` + `#notice` (tlmn), `#hub` + `#actions` +
//! `#result`/`#result-body` (tt). Container rỗng được CSS ẩn
//! (`:empty { display: none }`) nên game nào không dùng thì không hiện.
//! Trang nhẹ: HTML + CSS + JS mỗi game < 60KB, không webfont, không CDN.

use games::game_token::GAME_NAMES;

/// Tiêu đề trang theo game.
pub fn game_page_title(game: &str) -> &'static str {
    match game {
        "tt" => "Tu Tiên · Phi Thăng Tiên Giới",
        "caro" => "Caro",
        "tlmn" => "Tiến Lên Miền Nam",
        "noitu" => "Nối Từ",
        "sam" => "Sâm Lốc",
        _ => "Game",
    }
}

/// Tên game có trang web không.
pub fn is_known_game(game: &str) -> bool {
    GAME_NAMES.contains(&game)
}

fn esc_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Trang game: shell + script riêng của game. Token đã validate trước
/// khi gọi (xem `game_api::game_page`); trang chỉ phục vụ người cầm
/// token hợp lệ nên nhúng token vào HTML là an toàn.
pub fn game_page(game: &str, token: &str) -> String {
    let title = game_page_title(game);
    let token = esc_attr(token);
    format!(
        r#"<!doctype html>
<html lang="vi">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>{title} · JOHNTRAN</title>
<link rel="stylesheet" href="/game.css">
</head>
<body data-game="{game}" data-token="{token}">
<main class="wrap">
  <header class="top">
    <div>
      <h1>{title}</h1>
      <p class="muted">JOHNTRAN · Chơi trên web — kết quả ván được đăng riêng vào nhóm</p>
    </div>
    <span class="pill" id="conn">Đang tải…</span>
  </header>
  <div class="wallet" id="wallet"></div>
  <div class="notice" id="notice"></div>
  <div id="toast" class="toast" hidden></div>
  <div class="card" id="hub"></div>
  <section id="app" class="panel" aria-live="polite"></section>
  <div id="actions"></div>
  <div class="card" id="result" style="display:none"><div id="result-body"></div></div>
  <footer class="muted small">Link chỉ dùng được cho bạn, trong nhóm này, trong 24 giờ. Hết hạn thì gõ lại lệnh trong nhóm để lấy link mới.</footer>
</main>
<script>window.GAME={{name:"{game}",token:"{token}"}};</script>
<script src="/game_shell.js"></script>
<script src="/game_{game}.js"></script>
</body>
</html>"#,
        title = title,
        game = game,
        token = token,
    )
}

/// Trang lỗi khi token sai/hết hạn (HTTP 401, vẫn HTML đẹp).
/// `game` rỗng = game không tồn tại.
pub fn expired_page(game: &str) -> String {
    let cmd = if game.is_empty() {
        "/menu".to_string()
    } else {
        format!("/{game}")
    };
    format!(
        r#"<!doctype html><html lang="vi"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Link hết hạn · JOHNTRAN</title>
<link rel="stylesheet" href="/game.css">
</head><body><div class="wrap"><div class="card center" style="margin-top:32px">
<h1>Link hết hạn</h1>
<p class="muted">Link game này đã hết hạn (24 giờ) hoặc không đúng nhóm/người chơi.
Token không bền qua restart bot.</p>
<p>Gõ lại <b class="num">{cmd}</b> trong nhóm để lấy link mới.</p>
</div></div></body></html>"#
    )
}

/// Trang lỗi chung (404 game không tồn tại...).
pub fn error_page(title: &str, msg: &str) -> String {
    format!(
        r#"<!doctype html><html lang="vi"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>{title} · JOHNTRAN</title>
<link rel="stylesheet" href="/game.css">
</head><body><main class="wrap"><section class="panel center">
<h1>{title}</h1>
<p class="muted">{msg}</p>
</section></main></body></html>"#
    )
}
