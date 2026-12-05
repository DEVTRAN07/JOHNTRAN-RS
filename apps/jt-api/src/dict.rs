//! Tra từ điển Việt bundle kèm service.
//!
//! Nguồn: Free Vietnamese Dictionary Project (Hồ Ngọc Đức, 1997–2003),
//! GPL-2.0, re-host tại everyhue.me (file gốc định dạng DICT, đã convert
//! sang TSV `từ \t nghĩa` — xem `dict/README.md`).
//! - `vi-vi.tsv`: Việt–Việt, 29.691 mục.
//! - `vi-en.tsv`: Việt–Anh, 23.429 mục.

use std::collections::HashMap;

/// Gấp dấu tiếng Việt về chữ không dấu để tra cứu khi user gõ không dấu.
pub fn fold_diacritics(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ả' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'ấ' | 'ầ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ê' | 'ẽ' | 'ẻ' | 'ẹ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'î' | 'ĩ' | 'ỉ' | 'ị' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ỏ' | 'ọ' | 'ơ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'ố' | 'ồ'
            | 'ổ' | 'ỗ' | 'ộ' => 'o',
            'ù' | 'ú' | 'û' | 'ũ' | 'ủ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ŷ' | 'ỹ' | 'ỷ' | 'ỵ' => 'y',
            'đ' => 'd',
            other => other,
        })
        .collect()
}

pub fn normalize(word: &str) -> String {
    word
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct Dict {
    /// key: từ đã chuẩn hoá (có dấu, thường) -> (từ gốc, nghĩa Việt–Việt)
    vi_vi: HashMap<String, (String, String)>,
    /// key: từ đã chuẩn hoá -> (từ gốc, nghĩa Việt–Anh)
    vi_en: HashMap<String, (String, String)>,
    /// key: từ đã gấp dấu -> từ đã chuẩn hoá (tra không dấu)
    folded: HashMap<String, String>,
}

fn load_tsv(text: &str) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let Some((word, def)) = line.split_once('\t') else {
            continue;
        };
        let word = word.trim();
        let def = def.trim();
        if word.is_empty() || def.is_empty() {
            continue;
        }
        map.entry(normalize(word))
            .or_insert_with(|| (word.to_string(), def.to_string()));
    }
    map
}

impl Dict {
    pub fn bundled() -> Self {
        let vi_vi = load_tsv(include_str!("../dict/vi-vi.tsv"));
        let vi_en = load_tsv(include_str!("../dict/vi-en.tsv"));
        let mut folded = HashMap::new();
        for key in vi_vi.keys().chain(vi_en.keys()) {
            folded.entry(fold_diacritics(key)).or_insert_with(|| key.clone());
        }
        Self { vi_vi, vi_en, folded }
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.vi_vi.len(), self.vi_en.len())
    }

    /// Tra chính xác (có dấu) rồi fallback không dấu. Trả (từ gốc, nghĩa Vi, nghĩa En).
    pub fn lookup(&self, word: &str) -> Option<(String, Option<String>, Option<String>)> {
        let key = normalize(word);
        if key.is_empty() {
            return None;
        }
        let resolved = if self.vi_vi.contains_key(&key) || self.vi_en.contains_key(&key) {
            key.clone()
        } else {
            self.folded.get(&fold_diacritics(&key))?.clone()
        };
        let vi = self.vi_vi.get(&resolved);
        let en = self.vi_en.get(&resolved);
        if vi.is_none() && en.is_none() {
            return None;
        }
        let display = vi
            .map(|(w, _)| w.clone())
            .or_else(|| en.map(|(w, _)| w.clone()))
            .unwrap_or(resolved);
        Some((
            display,
            vi.map(|(_, d)| d.clone()),
            en.map(|(_, d)| d.clone()),
        ))
    }

    /// Gợi ý tối đa `limit` từ bắt đầu bằng `prefix` (so không dấu).
    pub fn suggest(&self, prefix: &str, limit: usize) -> Vec<String> {
        let p = fold_diacritics(&normalize(prefix));
        if p.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (word, _) in self.vi_vi.iter().chain(self.vi_en.iter()) {
            if fold_diacritics(word).starts_with(&p) && seen.insert(word.clone()) {
                out.push(word.clone());
                if out.len() >= limit {
                    break;
                }
            }
        }
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_co_dau_va_khong_dau() {
        let d = Dict::bundled();
        let (vi_n, en_n) = d.counts();
        assert!(vi_n >= 29_000, "vi-vi {vi_n}");
        assert!(en_n >= 23_000, "vi-en {en_n}");
        let (w, vi, en) = d.lookup("yêu").expect("yeu phai co");
        assert_eq!(w, "yêu");
        assert!(vi.unwrap().contains("tình cảm"));
        assert!(en.is_some());
        // Gõ không dấu vẫn ra.
        assert!(d.lookup("yeu").is_some());
        assert!(d.lookup("  YÊU  ").is_some());
        assert!(d.lookup("từ-không-có-trong-từ-điển-xyz").is_none());
    }

    #[test]
    fn suggest_prefix() {
        let d = Dict::bundled();
        let s = d.suggest("yeu", 5);
        assert!(!s.is_empty());
        assert!(s.iter().any(|w| w.starts_with("yêu")));
    }
}
