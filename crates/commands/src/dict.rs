//! Adapter từ điển tiếng Việt LOCAL — thay API `dict.minhqnd.com/api/v1`.
//!
//! Trước đây module này gọi HTTP (`lookup`/`suggest`); nay mọi tra cứu
//! chạy trên dataset bundle trong repo (`assets/vi_dict.tsv`, xem
//! `assets/vi_dict.README.md` + `games::local_dict`) — không mạng,
//! không timeout, không dep mới. Giữ nguyên 4 hàm public + chữ ký để
//! mọi caller (`fun.rs` `nt check`/`nt words`/solo bot, panel web
//! `game_api_noitu.rs`) không phải sửa:
//!
//! - [`lookup_term`]: tra nghĩa 1 từ/cụm (TSV → curated → dự phòng).
//! - [`fetch_suggestions`]: gợi ý tối đa 20 từ bắt đầu bằng tiền tố.
//! - [`refresh_api_pool`]: nạp pool Ghép Chữ (tối đa 160 mục) từ các
//!   cụm chơi được ngẫu nhiên trong TSV — chạy ngay, không nền HTTP.
//! - [`find_dynamic_reply`]: tìm cụm nối tiếp cho lượt bot solo.
//!
//! Mọi lỗi trả `None`/`[]` — không bao giờ panic hay làm rớt lệnh
//! đang chạy (như adapter HTTP cũ).

use std::collections::HashSet;

use games::ghepchu::{self, DictEntry};
use games::local_dict;

/// Số gợi ý tối đa mỗi lần gọi — khớp giới hạn `limit=20` của API cũ.
const SUGGEST_LIMIT: usize = 20;

/// Tra nghĩa 1 từ/cụm (JS `lookupVietnameseTerm`, nay local).
///
/// Trả `None` khi từ không có trong TSV, kho curated lẫn kho dự phòng
/// — caller sẽ rơi về tra offline như trước (handler `lookup_offline`).
pub async fn lookup_term(term: &str) -> Option<DictEntry> {
    local_dict::lookup(term)
}

/// Gợi ý từ bắt đầu bằng `prefix` (JS `fetchSuggestions`, nay local).
pub async fn fetch_suggestions(prefix: &str) -> Vec<String> {
    local_dict::suggest(prefix, SUGGEST_LIMIT)
}

/// Nạp thêm từ local vào pool Ghép Chữ (JS `refreshApiWordPool`,
/// nay local): chọn ngẫu nhiên các cụm chơi được chưa có trong pool
/// cho tới khi đầy `API_POOL_MAX`. Không HTTP, chạy xong ngay.
pub async fn refresh_api_pool() {
    let have = ghepchu::api_pool_len();
    if have >= ghepchu::API_POOL_MAX {
        return;
    }
    let used: HashSet<String> = ghepchu::api_pool_entries()
        .iter()
        .map(|entry| ghepchu::normalize_answer(&entry.answer))
        .collect();
    let mut rng = rand::thread_rng();
    for entry in local_dict::random_playable(&mut rng, ghepchu::API_POOL_MAX - have, &used) {
        if ghepchu::is_playable_phrase(&entry.answer) {
            ghepchu::api_pool_insert(entry);
        }
    }
}

/// Tìm cụm động cho lượt bot solo (JS `findDynamicReply` +
/// `getPhraseMeaning`, nay local): gợi ý theo tiếng cần nối → trả cụm
/// đầu tiên có nghĩa tiếng Việt, chưa dùng, chơi được (2–4 tiếng).
/// `None` khi không có cụm nào đạt — handler sẽ cho người thắng.
pub async fn find_dynamic_reply(need: &str, used: &[String]) -> Option<DictEntry> {
    for word in local_dict::suggest(need, SUGGEST_LIMIT) {
        let normalized = ghepchu::normalize_phrase(&word);
        if normalized.is_empty() || used.iter().any(|u| u == &normalized) {
            continue;
        }
        if !ghepchu::is_playable_phrase(&word) {
            continue;
        }
        // Cụm phải nối đúng tiếng cần (gợi ý đôi khi trả từ gần đúng).
        let first = normalized.split_whitespace().next().unwrap_or("");
        if first != ghepchu::normalize_phrase(need) {
            continue;
        }
        if let Some(entry) = local_dict::lookup(&word) {
            if !entry.definition.trim().is_empty() {
                return Some(entry);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use games::ghepchu;

    #[tokio::test]
    async fn lookup_local_tra_nghia_y_nhu_api_cu() {
        let entry = lookup_term("trí tuệ").await.expect("trí tuệ phải có");
        assert_eq!(
            entry.definition,
            "khả năng nhận thức lí tính đạt đến một trình độ nhất định"
        );
        assert_eq!(entry.dictionary_source, local_dict::VNTK_SOURCE);
        assert!(lookup_term("không có từ này xyz").await.is_none());
    }

    #[tokio::test]
    async fn goi_y_local_va_tim_cum_dong_cho_bot_solo() {
        let words = fetch_suggestions("học").await;
        assert!(!words.is_empty());
        assert!(words.len() <= 20);
        assert!(words.iter().all(|w| w.starts_with("học")));
        assert!(fetch_suggestions("").await.is_empty());

        // Bot cần nối tiếng "học": phải trả cụm bắt đầu bằng "học",
        // chơi được, có nghĩa — như findDynamicReply của API cũ.
        let used: Vec<String> = Vec::new();
        let reply = find_dynamic_reply("học", &used).await.expect("phải nối được");
        assert!(ghepchu::is_playable_phrase(&reply.answer));
        assert_eq!(
            reply.answer.split_whitespace().next().unwrap_or(""),
            "học"
        );
        assert!(!reply.definition.trim().is_empty());
        // Cụm đã dùng thì không trả lại.
        let used = vec![ghepchu::normalize_phrase(&reply.answer)];
        let again = find_dynamic_reply("học", &used).await;
        assert!(again.is_none() || ghepchu::normalize_phrase(&again.unwrap().answer) != used[0]);
    }

    #[tokio::test]
    async fn nap_pool_local_day_160_muc_choi_duoc() {
        // Pool là global tĩnh (không có hàm clear ngoài crate games):
        // nạp 1 lần là đầy 160, nạp lại không vượt giới hạn.
        refresh_api_pool().await;
        assert_eq!(ghepchu::api_pool_len(), ghepchu::API_POOL_MAX);
        assert!(ghepchu::api_pool_entries()
            .iter()
            .all(|e| ghepchu::is_playable_phrase(&e.answer)));
        refresh_api_pool().await;
        assert_eq!(ghepchu::api_pool_len(), ghepchu::API_POOL_MAX);
    }
}
