//! Token link game web — mint/validate cho 5 game lên web (DESIGN.md §4).
//!
//! Token gắn `uid` + `thread_id` + `game` + `name` (tên hiển thị lúc
//! mint — caro/tlmn dùng làm tên người chơi), hạn 24h, chỉ sống trong
//! RAM (restart bot là mất — người chơi gõ lại lệnh để lấy link mới).
//! Mint 24 byte ngẫu nhiên → base64url KHÔNG padding (`base64 0.22`,
//! đã có trong Cargo.lock) = 32 ký tự `[A-Za-z0-9_-]`.
//! Router (mint link lúc trả entry card trong `fun.rs`) và panel
//! (validate lúc phục vụ web) đều dùng chung global này nên không tạo
//! chu trình phụ thuộc.
//!
//! Tên hàm: `mint` (3 tham số, tên rỗng) + `mint_named` (4 tham số,
//! có tên) là tên chính; `mint_game_token` / `validate_game_token`
//! giữ làm alias cho code cũ (noitu/tt), `validate` là alias ngắn.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

/// Hạn token: 24 giờ (ms).
pub const GAME_TOKEN_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// Tên 5 game đã lên web.
pub const GAME_NAMES: [&str; 5] = ["tt", "caro", "tlmn", "noitu", "sam"];

/// 1 token link game đã mint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameToken {
    /// UID Zalo của người lấy link (mọi action web dùng uid này,
    /// KHÔNG tin uid client gửi).
    pub uid: String,
    /// Nhóm game thuộc về (link nhóm A không mở được game nhóm B).
    pub thread_id: String,
    /// Tên game: `tt` | `caro` | `tlmn` | `noitu` | `sam`.
    pub game: String,
    /// Tên hiển thị lúc mint (caro/tlmn dùng làm tên người chơi;
    /// rỗng thì game tự lấy tên mặc định).
    pub name: String,
    /// Epoch ms lúc hết hạn.
    pub expires_ms: u64,
}

fn tokens() -> &'static Mutex<HashMap<String, GameToken>> {
    static TOKENS: std::sync::OnceLock<Mutex<HashMap<String, GameToken>>> =
        std::sync::OnceLock::new();
    TOKENS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_map() -> std::sync::MutexGuard<'static, HashMap<String, GameToken>> {
    tokens().lock().unwrap_or_else(|e| e.into_inner())
}

/// Mint token mới cho (uid, thread_id, game, name). Dọn các token đã
/// hết hạn trong cùng lần mint để map không phình vô hạn.
pub fn mint_named(uid: &str, thread_id: &str, game: &str, name: &str) -> String {
    let bytes: [u8; 24] = rand::random();
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let now = crate::now_ms();
    let mut map = lock_map();
    map.retain(|_, t| now < t.expires_ms);
    map.insert(
        token.clone(),
        GameToken {
            uid: uid.to_string(),
            thread_id: thread_id.to_string(),
            game: game.to_string(),
            name: name.to_string(),
            expires_ms: now.saturating_add(GAME_TOKEN_TTL_MS),
        },
    );
    token
}

/// Mint token mới cho (uid, thread_id, game), tên rỗng.
pub fn mint(uid: &str, thread_id: &str, game: &str) -> String {
    mint_named(uid, thread_id, game, "")
}

/// Alias của `mint` (tên cũ, noitu/tt dùng).
pub fn mint_game_token(uid: &str, thread_id: &str, game: &str) -> String {
    mint(uid, thread_id, game)
}

/// Validate token cho đúng game: còn trong map + đúng game + chưa hết hạn.
/// Token sai / sai game / hết hạn → None.
pub fn validate_game_token(token: &str, game: &str) -> Option<GameToken> {
    if token.is_empty() {
        return None;
    }
    let map = lock_map();
    let t = map.get(token)?;
    if t.game != game {
        return None;
    }
    if crate::now_ms() >= t.expires_ms {
        return None;
    }
    Some(t.clone())
}

/// Alias của `validate_game_token`.
pub fn validate(token: &str, game: &str) -> Option<GameToken> {
    validate_game_token(token, game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_roi_validate_dung_game() {
        let tok = mint_game_token("u1", "g1", "noitu");
        assert_eq!(tok.len(), 32, "24 byte base64url khong padding = 32 ky tu");
        assert!(!tok.contains(['+', '/', '=']), "token phai an toan URL");
        assert!(tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let v = validate_game_token(&tok, "noitu").expect("token moi mint phai hop le");
        assert_eq!(v.uid, "u1");
        assert_eq!(v.thread_id, "g1");
        assert_eq!(v.game, "noitu");
        assert_eq!(v.name, "");
        assert!(v.expires_ms > crate::now_ms());
    }

    #[test]
    fn mint_named_giu_ten_nguoi_choi() {
        let tok = mint_named("u1", "g1", "caro", "Quang");
        let v = validate(&tok, "caro").expect("token named phai hop le");
        assert_eq!(v.name, "Quang");
        let tok2 = mint("u1", "g1", "tlmn");
        assert_ne!(tok, tok2);
        assert_eq!(validate(&tok2, "tlmn").unwrap().name, "");
    }

    #[test]
    fn validate_sai_game_hoac_token_la_tra_none() {
        let tok = mint_game_token("u1", "g1", "noitu");
        assert!(validate_game_token(&tok, "caro").is_none());
        assert!(validate_game_token("khong-co-token-nay", "noitu").is_none());
        assert!(validate_game_token("", "noitu").is_none());
    }

    #[test]
    fn token_het_han_tra_none() {
        let tok = mint_game_token("u1", "g1", "sam");
        {
            let mut map = lock_map();
            if let Some(t) = map.get_mut(&tok) {
                t.expires_ms = 0;
            }
        }
        assert!(validate_game_token(&tok, "sam").is_none());
    }
}
