//! Asset tĩnh game web — `include_str!` theo mẫu `page.rs`
//! (CSS/JS nhúng vào binary, không đọc đĩa lúc chạy).
//!
//! Bản gộp đủ 5 game: mỗi game = CSS chung + shell chung + JS riêng,
//! tổng < 60KB/game (§7: css ~9.5KB + shell ~4KB + JS game lớn nhất
//! ~12KB + HTML ~4KB).

/// CSS chung game web (Aurora Flat, mobile-first).
pub const GAME_CSS: &str = include_str!("game.css");

/// Shell JS chung (fetch API, token, polling 2s, toast).
pub const GAME_SHELL_JS: &str = include_str!("game_shell.js");

/// JS riêng Cờ Caro.
pub const GAME_CARO_JS: &str = include_str!("game_caro.js");

/// JS riêng Nối Từ.
pub const GAME_NOITU_JS: &str = include_str!("game_noitu.js");

/// JS riêng Sâm Lốc.
pub const GAME_SAM_JS: &str = include_str!("game_sam.js");

/// JS riêng Tiến Lên Miền Nam.
pub const GAME_TLMN_JS: &str = include_str!("game_tlmn.js");

/// JS riêng Tu Tiên.
pub const GAME_TT_JS: &str = include_str!("game_tt.js");

/// JS riêng của 1 game theo tên (`tt` | `caro` | `tlmn` | `noitu` | `sam`).
/// Game lạ → None.
pub fn game_js(name: &str) -> Option<&'static str> {
    match name {
        "caro" => Some(GAME_CARO_JS),
        "noitu" => Some(GAME_NOITU_JS),
        "sam" => Some(GAME_SAM_JS),
        "tlmn" => Some(GAME_TLMN_JS),
        "tt" => Some(GAME_TT_JS),
        _ => None,
    }
}
