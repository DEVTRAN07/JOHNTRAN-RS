//! Từ điển tiếng Việt LOCAL — thay API `dict.minhqnd.com`.
//!
//! Dataset dùng chung cho cả bot lẫn service `apps/jt-api`: file TSV
//! duy nhất ở `assets/vi_dict.tsv` (đường dẫn từ gốc repo), 9.905 mục
//! `từ<TAB>nghĩa<TAB>nguồn` (`vntk` = vntk/dictionary, MIT;
//! `local` = 1 mục viết tay `xin chào`). Chi tiết nguồn, giấy phép,
//! quy tắc lọc và cách tạo lại: `assets/vi_dict.README.md` +
//! `assets/gen_vi_dict.py`.
//!
//! Bot nạp bằng `include_str!` lúc biên dịch — không HTTP, không dep
//! mới, không file runtime. Service `apps/jt-api` đọc cùng file đó
//! (từ `apps/jt-api/src/` cũng là `../../assets/vi_dict.tsv`)
//! hoặc dùng trực tiếp module này qua crate `games`.
//!
//! Thứ tự tra cứu (giữ hành vi cũ: từ điển ngoài trước, kho repo sau):
//! TSV → nghĩa curated (`NoituStore::curated_meaning`) → kho dự phòng
//! (`FALLBACK_WORD_BANK`). `suggest` chỉ tìm trên TSV (đủ cho lượt
//! bot solo và nạp pool).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use rand::Rng;
use rand::seq::SliceRandom;

use crate::ghepchu::{is_playable_phrase, normalize_answer, normalize_phrase, DictEntry};
use crate::noitu::NoituStore;

/// TSV dataset dùng chung (đường dẫn tương đối theo file này:
/// `crates/games/src/` → `../../../assets/vi_dict.tsv` = gốc repo).
pub const LOCAL_DICT_TSV: &str = include_str!("../../../assets/vi_dict.tsv");

/// Nguồn hiển thị cho mục lấy từ vntk/dictionary (MIT).
pub const VNTK_SOURCE: &str = "vntk/dictionary (MIT)";
/// Nguồn hiển thị cho mục viết tay trong TSV.
pub const LOCAL_SOURCE: &str = "Kho từ JOHNTRAN";

/// Từ điển local đã nạp (parse 1 lần, dùng chung cả process).
pub struct LocalDict {
    entries: HashMap<String, DictEntry>,
    /// Mọi khóa đã sắp xếp (để `suggest` quét tiền tố theo thứ tự ABC).
    keys_sorted: Vec<String>,
    /// Khóa các cụm chơi được cho /ghepchu (để nạp pool ngẫu nhiên).
    playable_keys: Vec<String>,
}

fn load() -> LocalDict {
    let mut entries: HashMap<String, DictEntry> = HashMap::new();
    for line in LOCAL_DICT_TSV.lines() {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(word), Some(definition), Some(source)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if word.is_empty() || definition.trim().is_empty() {
            continue;
        }
        let dictionary_source = match source {
            "local" => LOCAL_SOURCE,
            _ => VNTK_SOURCE,
        }
        .to_string();
        entries.insert(
            word.to_string(),
            DictEntry {
                answer: word.to_string(),
                definition: definition.to_string(),
                dictionary_source,
                source: "local".to_string(),
            },
        );
    }
    let mut keys_sorted: Vec<String> = entries.keys().cloned().collect();
    keys_sorted.sort();
    let playable_keys: Vec<String> = keys_sorted
        .iter()
        .filter(|key| is_playable_phrase(key))
        .cloned()
        .collect();
    LocalDict {
        entries,
        keys_sorted,
        playable_keys,
    }
}

/// Từ điển local (parse 1 lần ở lần dùng đầu).
pub fn local_dict() -> &'static LocalDict {
    static DICT: OnceLock<LocalDict> = OnceLock::new();
    DICT.get_or_init(load)
}

/// Tổng số mục trong TSV.
pub fn len() -> usize {
    local_dict().entries.len()
}

/// Số cụm chơi được cho /ghepchu trong TSV.
pub fn playable_len() -> usize {
    local_dict().playable_keys.len()
}

/// Tra nghĩa 1 từ/cụm: TSV → nghĩa curated → kho dự phòng.
/// `None` khi không có ở đâu (như API trả `exists: false`).
pub fn lookup(term: &str) -> Option<DictEntry> {
    let key = normalize_phrase(term);
    if key.is_empty() {
        return None;
    }
    let dict = local_dict();
    if let Some(entry) = dict.entries.get(&key) {
        return Some(entry.clone());
    }
    if let Some(definition) = NoituStore::curated_meaning(&key) {
        return Some(DictEntry {
            answer: key,
            definition: definition.to_string(),
            dictionary_source: "Kho ngữ nghĩa JOHNTRAN".to_string(),
            source: "local".to_string(),
        });
    }
    for (answer, definition) in crate::ghepchu::FALLBACK_WORD_BANK {
        if normalize_phrase(answer) == key {
            return Some(DictEntry::fallback(answer, definition));
        }
    }
    None
}

/// Gợi ý tối đa `limit` từ bắt đầu bằng `prefix` (theo ABC, như
/// `/suggest` của API cũ). Tiền tố rỗng → `[]`.
pub fn suggest(prefix: &str, limit: usize) -> Vec<String> {
    let key = normalize_phrase(prefix);
    if key.is_empty() || limit == 0 {
        return Vec::new();
    }
    let dict = local_dict();
    let start = dict.keys_sorted.partition_point(|k| k.as_str() < key.as_str());
    dict.keys_sorted[start..]
        .iter()
        .take_while(|k| k.starts_with(&key))
        .take(limit)
        .cloned()
        .collect()
}

/// `count` cụm chơi được ngẫu nhiên, chưa có trong `exclude`
/// (đáp án đã chuẩn hóa bằng `normalize_answer`).
pub fn random_playable<R: Rng>(
    rng: &mut R,
    count: usize,
    exclude: &HashSet<String>,
) -> Vec<DictEntry> {
    let dict = local_dict();
    let mut keys: Vec<&String> = dict.playable_keys.iter().collect();
    keys.shuffle(rng);
    keys.into_iter()
        .filter(|key| !exclude.contains(&normalize_answer(key)))
        .take(count)
        .filter_map(|key| dict.entries.get(key).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsv_nap_du_9905_muc_va_5839_cum_choi_duoc() {
        // Số này khớp file `assets/vi_dict.tsv` đã tạo (xem README):
        // đổi dataset thì cập nhật cả 2 con số này.
        assert_eq!(len(), 9_905);
        assert_eq!(playable_len(), 5_839);
        let dict = local_dict();
        assert!(dict.entries.values().all(|e| !e.definition.trim().is_empty()));
        assert!(dict.entries.values().all(|e| e.source == "local"));
    }

    #[test]
    fn tra_nghia_tsv_curated_va_du_phong() {
        // TSV (nghĩa y API cũ — vntk cũng là nguồn của API đó).
        let entry = lookup("trí tuệ").expect("trí tuệ phải có trong TSV");
        assert_eq!(
            entry.definition,
            "khả năng nhận thức lí tính đạt đến một trình độ nhất định"
        );
        assert_eq!(entry.dictionary_source, VNTK_SOURCE);
        // Mục viết tay trong TSV.
        let entry = lookup("xin chào").expect("xin chào phải có trong TSV");
        assert_eq!(entry.definition, "Lời chào khi gặp nhau.");
        assert_eq!(entry.dictionary_source, LOCAL_SOURCE);
        // Kho curated trong repo (không có trong TSV).
        let entry = lookup("học sinh").expect("học sinh phải có trong kho curated");
        assert_eq!(entry.definition, "Người học tập tại trường phổ thông.");
        assert_eq!(entry.dictionary_source, "Kho ngữ nghĩa JOHNTRAN");
        // Curated thắng kho dự phòng khi trùng từ ("mặt trời" có ở cả 2).
        let entry = lookup("mặt trời").expect("mặt trời phải có trong kho curated");
        assert_eq!(entry.dictionary_source, "Kho ngữ nghĩa JOHNTRAN");
        // Kho dự phòng (không có trong TSV lẫn curated).
        let entry = lookup("cánh đồng").expect("cánh đồng phải có trong kho dự phòng");
        assert_eq!(
            entry.definition,
            "Khu đất rộng dùng để trồng lúa hoặc hoa màu."
        );
        assert_eq!(entry.dictionary_source, "Kho dự phòng JOHNTRAN");
        // Từ lạ → None (như API exists:false).
        assert!(lookup("không có từ này xyz").is_none());
        assert!(lookup("").is_none());
        assert!(lookup("   ").is_none());
    }

    #[test]
    fn goi_y_theo_tien_to_theo_abc_gioi_han_20() {
        let words = suggest("học", 20);
        assert!(!words.is_empty());
        assert!(words.len() <= 20);
        assert!(words.iter().all(|w| w.starts_with("học")));
        let mut sorted = words.clone();
        sorted.sort();
        assert_eq!(words, sorted);
        assert!(suggest("", 20).is_empty());
        assert!(suggest("zzz", 20).is_empty());
        assert!(suggest("học", 0).is_empty());
    }

    #[test]
    fn cum_choi_duoc_ngau_nhien_khac_nhau_va_chua_dung() {
        let mut rng = rand::thread_rng();
        let exclude: HashSet<String> = ["trítuệ".to_string()].into_iter().collect();
        let picked = random_playable(&mut rng, 8, &exclude);
        assert_eq!(picked.len(), 8);
        assert!(picked.iter().all(|e| is_playable_phrase(&e.answer)));
        assert!(picked
            .iter()
            .all(|e| !exclude.contains(&normalize_answer(&e.answer))));
        let mut seen = HashSet::new();
        assert!(picked.iter().all(|e| seen.insert(e.answer.clone())));
    }
}
