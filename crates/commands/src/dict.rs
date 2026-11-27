//! Adapter từ điển tiếng Việt (`dict.minhqnd.com/api/v1`) — port JS
//! `lookupVietnameseTerm` / `fetchSuggestions` / `refreshApiWordPool` /
//! `findDynamicReply` (`ghepchuService.js`, `noitu.js`).
//!
//! Đây là biên HTTP duy nhất của game: state machine trong
//! `crates/games/src/ghepchu.rs` giữ pool đồng bộ, còn module này gọi
//! API rồi đẩy mục đã chuẩn hóa vào pool. Hết pool / lỗi mạng / timeout
//! → kho dự phòng 30 từ (như JS). Mọi lỗi HTTP trả `None`/`[]` —
//! không bao giờ panic hay làm rớt lệnh đang chạy.

use std::sync::OnceLock;
use std::time::Duration;

use games::ghepchu::{self, DictEntry};

const DICT_BASE: &str = "https://dict.minhqnd.com/api/v1";
/// Timeout tra cứu từ điển — khớp JS `getApiTimeout` mặc định (1800ms).
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(1800);
/// Timeout lượt bot solo tìm cụm động — khớp JS `findDynamicReply` (700ms).
const DYNAMIC_TIMEOUT: Duration = Duration::from_millis(700);
/// Số tiền tố gợi ý mỗi lần nạp pool — khớp JS `API_PREFIX_ATTEMPTS`.
const PREFIX_ATTEMPTS: usize = 4;

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(LOOKUP_TIMEOUT)
            .user_agent("JOHNTRAN-RS/4.0 (Zalo bot)")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Tra nghĩa 1 từ/cụm (JS `lookupVietnameseTerm`).
///
/// Trả `None` khi từ không tồn tại (`exists: false`), không có nghĩa
/// tiếng Việt, hoặc lỗi mạng/timeout — adapter/handler sẽ rơi về kho
/// offline (curated / dự phòng) như JS.
pub async fn lookup_term(term: &str) -> Option<DictEntry> {
    lookup_term_with_timeout(term, LOOKUP_TIMEOUT).await
}

async fn lookup_term_with_timeout(term: &str, timeout: Duration) -> Option<DictEntry> {
    let key = ghepchu::normalize_phrase(term);
    if key.is_empty() {
        return None;
    }
    let url = format!("{DICT_BASE}/lookup");
    let payload = client()
        .get(&url)
        .query(&[("word", key.as_str()), ("lang", "vi"), ("def_lang", "vi")])
        .header("Accept", "application/json")
        .timeout(timeout)
        .send()
        .await
        .ok()?;
    if !payload.status().is_success() {
        return None;
    }
    let text = payload.text().await.ok()?;
    let payload: serde_json::Value = serde_json::from_str(&text).ok()?;
    parse_lookup_payload(&payload, &key)
}

/// Parse body `/lookup` thành `DictEntry` (dùng chung cho lookup +
/// tra nghĩa cụm động). Shape JS: `{exists, word, results:
/// [{lang_code: "vi", meanings: [{definition_lang: "vi", definition,
/// source}]}]}`.
fn parse_lookup_payload(payload: &serde_json::Value, key: &str) -> Option<DictEntry> {
    if payload.get("exists")?.as_bool() != Some(true) {
        return None;
    }
    let results = payload.get("results")?.as_array()?;
    let vietnamese = results.iter().find(|item| {
        item.get("lang_code")
            .and_then(serde_json::Value::as_str)
            .map(|code| code.eq_ignore_ascii_case("vi"))
            .unwrap_or(false)
    })?;
    let meanings = vietnamese.get("meanings")?.as_array()?;
    let meaning = meanings.iter().find(|item| {
        item.get("definition_lang")
            .and_then(serde_json::Value::as_str)
            .map(|lang| lang.eq_ignore_ascii_case("vi"))
            .unwrap_or(true)
            && item
                .get("definition")
                .and_then(serde_json::Value::as_str)
                .map(|definition| !definition.trim().is_empty())
                .unwrap_or(false)
    })?;
    let definition = meaning
        .get("definition")
        .and_then(serde_json::Value::as_str)?
        .trim()
        .to_string();
    let dictionary_source = meaning
        .get("source")
        .and_then(serde_json::Value::as_str)
        .filter(|source| !source.trim().is_empty())
        .unwrap_or("dict.minhqnd.com")
        .to_string();
    let answer = payload
        .get("word")
        .and_then(serde_json::Value::as_str)
        .map(ghepchu::normalize_phrase)
        .filter(|word| !word.is_empty())
        .unwrap_or_else(|| key.to_string());
    Some(DictEntry {
        answer,
        definition,
        dictionary_source,
        source: "api".to_string(),
    })
}

/// Gợi ý từ bắt đầu bằng `prefix` (JS `fetchSuggestions`, `/suggest`).
pub async fn fetch_suggestions(prefix: &str) -> Vec<String> {
    let key = ghepchu::normalize_phrase(prefix);
    if key.is_empty() {
        return Vec::new();
    }
    let url = format!("{DICT_BASE}/suggest");
    let payload = client()
        .get(&url)
        .query(&[("q", key.as_str()), ("limit", "20")])
        .header("Accept", "application/json")
        .timeout(LOOKUP_TIMEOUT)
        .send()
        .await;
    let Ok(response) = payload else {
        return Vec::new();
    };
    if !response.status().is_success() {
        return Vec::new();
    }
    let Ok(text) = response.text().await else {
        return Vec::new();
    };
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    ghepchu::extract_suggestion_words(&payload)
}

/// Nạp thêm từ API vào pool Ghép Chữ (JS `refreshApiWordPool`):
/// chọn tiền tố gợi ý → lấy gợi ý song song → tra nghĩa tối đa
/// `API_LOOKUP_BATCH` ứng viên → đẩy mục chơi được vào pool.
/// Lỗi từng bước chỉ bỏ qua bước đó; không bao giờ fail cả lệnh.
pub async fn refresh_api_pool() {
    let prefixes =
        ghepchu::select_suggestion_prefixes(PREFIX_ATTEMPTS, &mut rand::thread_rng());
    let mut handles = Vec::with_capacity(prefixes.len());
    for prefix in prefixes {
        handles.push(tokio::spawn(async move {
            fetch_suggestions(&prefix).await
        }));
    }
    let mut suggestions: Vec<String> = Vec::new();
    for handle in handles {
        if let Ok(words) = handle.await {
            suggestions.extend(words);
        }
    }
    suggestions.sort();
    suggestions.dedup();
    let mut candidates: Vec<String> = suggestions
        .into_iter()
        .filter(|word| ghepchu::is_playable_phrase(word))
        .take(ghepchu::API_LOOKUP_BATCH)
        .collect();
    // Trộn ứng viên để mỗi lần nạp không lặp cùng 8 từ đầu.
    use rand::seq::SliceRandom;
    candidates.shuffle(&mut rand::thread_rng());
    let mut handles = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        handles.push(tokio::spawn(async move {
            lookup_term(&candidate).await
        }));
    }
    for handle in handles {
        if let Ok(Some(entry)) = handle.await {
            if ghepchu::is_playable_phrase(&entry.answer) {
                ghepchu::api_pool_insert(entry);
            }
        }
    }
}

/// Tìm cụm động cho lượt bot solo (JS `findDynamicReply` + `getPhraseMeaning`):
/// gợi ý theo tiếng cần nối → tra nghĩa từng cụm (700ms) → trả cụm
/// đầu tiên có nghĩa tiếng Việt, chưa dùng, chơi được (2–4 tiếng).
/// `None` khi API không có cụm nào đạt — handler sẽ cho người thắng.
pub async fn find_dynamic_reply(need: &str, used: &[String]) -> Option<DictEntry> {
    let suggestions = fetch_suggestions(need).await;
    for word in suggestions {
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
        if let Some(entry) = lookup_term_with_timeout(&word, DYNAMIC_TIMEOUT).await {
            if !entry.definition.trim().is_empty() {
                return Some(entry);
            }
        }
    }
    None
}
