//! /get dis — lấy khung Discord MỚI từ web elwey.fr.
//!
//! Nguồn chốt (user 2026-11-28 ~13:43 + link user gửi 13:47):
//! `https://elwey.fr/decorations/` — repo GitHub DEVTRAN07/Discord-decor
//! KHÔNG có khung dis mới, phải lấy từ web của Dis. Trang elwey tải
//! được, không chặn bot, 708 khung, HTML tĩnh dễ parse: mỗi khung là
//! 1 `<li>` chứa ảnh `a_<hash>.png` + tên + collection.
//!
//! Kiểm lại vòng 2 (2026-12-05, GitHub API `git/trees` recursive):
//! Discord-decor chỉ có 200 file PNG + `menu.jpg`, tên file dạng
//! `{id}_{slug}.png` — KHÔNG có hash Discord 32-hex (cần để so trùng
//! với khung đã có + dựng URL CDN), KHÔNG có tên hiển thị, KHÔNG có
//! collection (cần để gán mục mới), và không có khung nào mới hơn
//! những khung bot đã có. Vì vậy GIỮ NGUYÊN elwey, không thay bằng repo.
//!
//! Ảnh elwey và Discord CDN
//! (`cdn.discordapp.com/avatar-decoration-presets/<hash>.png`) byte
//! giống hệt nhau, PNG 288×288 APNG 60 frame — tải từ CDN Discord
//! (nguồn gốc), lỗi thì thử lại URL elwey.
//!
//! Quy tắc lọc (user chốt 13:33 + nhắc lại 13:48): LOẠI BỎ mọi khung
//! trùng với 168 khung đã có (so hash trong tên file + tên chuẩn hoá),
//! CHỈ lấy khung hoàn toàn mới. Gán mục linh hoạt: trùng 1 trong 10
//! mục cũ (tính điểm từ khóa từ tên mục + tên khung trong mục) thì
//! thêm vào mục đó, không trùng mục nào thì TẠO MỤC MỚI theo tên
//! collection trên elwey.
//!
//! Module này chỉ chứa logic thuần (parse HTML, chuẩn hoá, tính điểm
//! mục) — việc tải HTTP + ghi overlay nằm ở router/autocmds.

use super::autocmds::{stk_frames_in_category_static, STK_CATEGORIES};
use std::collections::HashSet;

/// Trang danh sách khung Discord trên elwey.fr.
pub const ELWEY_DECORATIONS_URL: &str = "https://elwey.fr/decorations/";
/// CDN gốc của Discord cho avatar decorations (ảnh `a_<hash>.png`).
pub const DISCORD_CDN_DECOR_BASE: &str =
    "https://cdn.discordapp.com/avatar-decoration-presets";
/// Ảnh elwey tự host (dự phòng khi CDN Discord lỗi).
pub const ELWEY_IMG_BASE: &str = "https://elwey.fr/assets/collectibles/avatar_decorations";
/// Tối đa khung mới lấy trong 1 lần gọi /get dis (COMMAND_TIMEOUT 25s).
pub const GETDIS_MAX_PER_CALL: usize = 20;
/// Giới hạn mặc định khi gõ `/get dis` trần.
pub const GETDIS_DEFAULT_LIMIT: usize = 20;

/// 1 khung trên trang elwey (hash là định danh thật của Discord).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElweyFrame {
    /// Hash 32 ký tự hex sau `a_` (vd `e81e1e612b7f8e117aab78bd93a7b13f`).
    pub hash: String,
    /// Tên khung trên elwey (vd `Jack Skellington (Base)`).
    pub name: String,
    /// Tên collection trên elwey (vd `L'Étrange Noël de monsieur Jack`).
    pub collection: String,
}

/// URL tải khung từ CDN Discord.
pub fn elwey_frame_url_cdn(hash: &str) -> String {
    format!("{DISCORD_CDN_DECOR_BASE}/a_{hash}.png")
}

/// URL tải khung từ elwey (dự phòng).
pub fn elwey_frame_url_elwey(hash: &str) -> String {
    format!("{ELWEY_IMG_BASE}/a_{hash}.png")
}

/// Mẫu tên file CHUẨN của khung /stk: `{id}_a_{hash}.png`
/// (id = thứ tự khung, hash = định danh Discord 32 ký tự hex).
/// Khung tĩnh 1–10, khung Premium 201–220 và file trong repo
/// Discord-decor đều theo mẫu này; khung /get dis cũ lưu
/// `a_{hash}.png` (thiếu id) được `merge_stk_overlay_frames` +
/// migration lúc load đổi lại về mẫu này.
pub fn stk_overlay_file_name(id: u32, hash: &str) -> String {
    format!("{id}_a_{hash}.png")
}

/// Giải mã thực thể HTML thường gặp trong tên/collection elwey
/// (`&#39;`, `&amp;`, `&quot;`, `&lt;`, `&gt;`, `&#x27;`, `&#NNN;`,
/// `&#xHH;`, `&nbsp;`). Ký tự lạ không nhận ra thì giữ nguyên.
pub fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        let Some(semi) = rest.find(';') else {
            out.push_str(rest);
            break;
        };
        // Thực thể dài quá 10 ký tự thì không phải entity hợp lệ.
        if semi > 10 {
            out.push('&');
            rest = &rest[1..];
            continue;
        }
        let ent = &rest[1..semi];
        let decoded = match ent {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" => Some("'".to_string()),
            "nbsp" => Some(" ".to_string()),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            }
            _ if let Some(num) = ent.strip_prefix('#') => num
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string()),
            _ => None,
        };
        match decoded {
            Some(d) => out.push_str(&d),
            None => out.push_str(&rest[..=semi]),
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Khóa so trùng tên khung: chữ thường, chỉ giữ ký tự chữ/số
/// (bỏ khoảng trắng, dấu câu, dấu ngoặc). "Jack Skellington (Base)"
/// và "jack skellington base" cho cùng 1 khóa.
pub fn normalize_frame_key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Hash Discord trong tên file khung (`1_a_<hash>.png`,
/// `a_<hash>.png`) → `Some(hash)`. File không có hash (vd
/// `11_sakura.png`) → None (chỉ so được bằng tên).
pub fn frame_hash_of_file(file: &str) -> Option<String> {
    let base = file.rsplit('/').next().unwrap_or(file);
    let stem = base.strip_suffix(".png").unwrap_or(base);
    // Dạng "1_a_<hash>": hash là phần sau "_a_" cuối; dạng "a_<hash>"
    // (không có id): hash là phần sau tiền tố "a_".
    let hash = stem
        .rsplit("_a_")
        .next()
        .filter(|h| h.len() == 32)
        .or_else(|| stem.strip_prefix("a_").filter(|h| h.len() == 32))?;
    if hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hash.to_string())
    } else {
        None
    }
}

/// Parse trang elwey: mỗi `<li>` có ảnh
/// `avatar_decorations/a_<hash>.png`, `<span>Tên</span>` và
/// `<span class="seo-tile-sub">Collection</span>`. Trang đổi cấu
/// trúc thì trả rỗng (router báo lỗi rõ, không bịa khung).
pub fn parse_elwey_decorations(html: &str) -> Vec<ElweyFrame> {
    let mut out: Vec<ElweyFrame> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut rest = html;
    while let Some(li_start) = rest.find("<li>") {
        let li = &rest[li_start..];
        let Some(li_end) = li.find("</li>") else {
            break;
        };
        let item = &li[..li_end];
        rest = &li[li_end + 5..];
        // Hash từ ảnh trong item.
        let Some(img_idx) = item.find("avatar_decorations/a_") else {
            continue;
        };
        let after = &item[img_idx + "avatar_decorations/a_".len()..];
        let hash: String = after.chars().take(32).collect();
        if hash.len() != 32
            || !hash.chars().all(|c| c.is_ascii_hexdigit())
            || !after[32..].starts_with(".png")
        {
            continue;
        }
        if !seen.insert(hash.clone()) {
            continue;
        }
        // Tên: <span>Tên</span> đầu tiên (không phải seo-tile-sub).
        let name = extract_span_text(item, "<span>")
            .or_else(|| {
                // Dự phòng: lấy từ alt của <img ... alt="Tên — Discord ...">.
                let alt = extract_attr(item, "alt=\"")?;
                alt.split(" — Discord").next().map(|s| s.to_string())
            })
            .unwrap_or_default();
        let collection =
            extract_span_text(item, "<span class=\"seo-tile-sub\">").unwrap_or_default();
        if name.trim().is_empty() {
            continue;
        }
        out.push(ElweyFrame {
            hash,
            name: decode_html_entities(name.trim()),
            collection: decode_html_entities(collection.trim()),
        });
    }
    out
}

/// Lấy text trong `<span ...>...</span>` đầu tiên khớp đúng tag mở.
fn extract_span_text(item: &str, open: &str) -> Option<String> {
    let start = item.find(open)? + open.len();
    let end = item[start..].find("</span>")?;
    Some(item[start..start + end].to_string())
}

/// Lấy giá trị thuộc tính `attr="..."` đầu tiên trong item.
fn extract_attr<'a>(item: &'a str, attr: &str) -> Option<&'a str> {
    let start = item.find(attr)? + attr.len();
    let end = item[start..].find('"')?;
    Some(&item[start..start + end])
}

/// Tách từ khóa từ 1 chuỗi: chữ thường, tách theo ký tự không phải
/// chữ/số, bỏ từ ngắn (< 3 ký tự) và stopword tiếng Anh.
fn frame_words(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            w.len() >= 3
                && !matches!(
                    *w,
                    "the" | "and" | "for" | "with" | "from" | "that" | "this"
                )
        })
        .map(|w| w.to_string())
        .collect()
}

/// Gán khung mới vào 1 trong 10 mục cũ: tính điểm từ khóa — từ trong
/// TÊN MỤC nhân 2, từ trong tên khung của mục nhân 1; từ khóa lấy từ
/// tên + collection elwey. Điểm cao nhất > 0 thì trúng mục đó (hòa
/// thì lấy mục số nhỏ nhất); không từ nào trùng → None (tạo mục mới).
/// Bảng từ khóa suy ra trực tiếp từ catalog tĩnh (tên mục + tên khung
/// thật trong mục), không hardcode tay từng từ.
pub fn match_stk_category(name: &str, collection: &str) -> Option<u32> {
    let mut input = frame_words(name);
    input.extend(frame_words(collection));
    if input.is_empty() {
        return None;
    }
    let mut best: Option<(u32, i32)> = None;
    for cat in STK_CATEGORIES {
        let name_words = frame_words(cat.name);
        let mut frame_words_set: HashSet<String> = HashSet::new();
        for d in stk_frames_in_category_static(cat.id) {
            frame_words_set.extend(frame_words(d.name));
            frame_words_set.extend(frame_words(d.vi));
        }
        let mut score = 0i32;
        for w in &input {
            if name_words.contains(w) {
                score += 2;
            } else if frame_words_set.contains(w) {
                score += 1;
            }
        }
        if score > 0 && best.map(|(_, s)| score > s).unwrap_or(true) {
            best = Some((cat.id, score));
        }
    }
    best.map(|(id, _)| id)
}

/// Icon cho mục MỚI tạo từ tên collection elwey (theo từ khóa trong
/// tên collection; không khớp thì ✨).
pub fn new_category_icon(collection: &str) -> &'static str {
    let c = collection.to_lowercase();
    if c.contains("halloween") || c.contains("spooky") || c.contains("horror") {
        "🎃"
    } else if c.contains("noel")
        || c.contains("christmas")
        || c.contains("xmas")
        || c.contains("winter")
    {
        "🎄"
    } else if c.contains("anime") || c.contains("manga") || c.contains("sakura") {
        "🌸"
    } else if c.contains("game") || c.contains("gaming") || c.contains("arcade") {
        "🎮"
    } else if c.contains("love") || c.contains("valentin") || c.contains("heart") {
        "💖"
    } else if c.contains("magic") || c.contains("witch") || c.contains("wizard") {
        "🔮"
    } else if c.contains("cat") || c.contains("dog") || c.contains("animal") || c.contains("pet")
    {
        "🐾"
    } else if c.contains("music") || c.contains("dj") {
        "🎵"
    } else if c.contains("dragon") {
        "🐉"
    } else if c.contains("space") || c.contains("cosmos") || c.contains("galaxy") {
        "🌌"
    } else if c.contains("sea") || c.contains("ocean") || c.contains("water") {
        "🌊"
    } else if c.contains("fire") || c.contains("flame") {
        "🔥"
    } else {
        "✨"
    }
}

/// Text hướng dẫn lệnh `get` (cả 2 subcommand `dis` + `qr` — arm `qr`
/// do worker /get qr thêm khi merge).
pub fn get_usage(prefix: &str) -> String {
    format!(
        "Cú pháp:\n• {prefix}get dis [số_lượng] — lấy khung Discord mới từ web Dis (tối đa 20/lần)\n• {prefix}get qr <chữ/link> — tạo mã QR"
    )
}

/// Text hướng dẫn riêng `/get dis`.
pub fn getdis_usage(prefix: &str) -> String {
    format!(
        "Cú pháp: {prefix}get dis [số_lượng]\nLấy khung Discord mới từ web Dis (tối đa 20 khung/lần, chỉ lấy khung chưa có). Ví dụ: {prefix}get dis"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HTML: &str = r#"<ul class="seo-grid"><li><a href="/collections/letrange-noel-de-monsieur-jack/"><img src="/assets/collectibles/avatar_decorations/a_e81e1e612b7f8e117aab78bd93a7b13f.png" alt="Jack Skellington (Base) — Discord avatar decoration" loading="lazy" width="160" height="160"><span>Jack Skellington (Base)</span><span class="seo-tile-sub">L&#39;Étrange Noël de monsieur Jack</span></a></li><li><a href="/decorations/lord-of-the-dead-blue/"><img src="/assets/collectibles/avatar_decorations/a_68fda5e61b1957d69913b52bda6fab31.png" alt="Lord of the Dead (Blue) — Discord avatar decoration" loading="lazy" width="160" height="160"><span>Lord of the Dead (Blue)</span><span class="seo-tile-sub">Underworld</span></a></li><li><a href="/collections/anime/"><img src="/assets/collectibles/avatar_decorations/a_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png" alt="Neko Dance — Discord avatar decoration" loading="lazy" width="160" height="160"><span>Neko Dance</span><span class="seo-tile-sub">Anime</span></a></li></ul>"#;

    #[test]
    fn parse_elwey_du_3_khung_va_giai_entity() {
        let frames = parse_elwey_decorations(SAMPLE_HTML);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].hash, "e81e1e612b7f8e117aab78bd93a7b13f");
        assert_eq!(frames[0].name, "Jack Skellington (Base)");
        assert_eq!(
            frames[0].collection,
            "L'Étrange Noël de monsieur Jack"
        );
        // Link /decorations/ (không phải /collections/) vẫn parse được.
        assert_eq!(frames[1].name, "Lord of the Dead (Blue)");
        assert_eq!(frames[1].collection, "Underworld");
        assert_eq!(frames[2].collection, "Anime");
        // Trùng hash thì chỉ lấy 1.
        let dup = parse_elwey_decorations(&format!("{SAMPLE_HTML}{SAMPLE_HTML}"));
        assert_eq!(dup.len(), 3);
        // Trang rỗng / sai cấu trúc → rỗng.
        assert!(parse_elwey_decorations("<html></html>").is_empty());
    }

    #[test]
    fn decode_html_entities_du_dang() {
        assert_eq!(decode_html_entities("L&#39;Étrange"), "L'Étrange");
        assert_eq!(decode_html_entities("A &amp; B"), "A & B");
        assert_eq!(decode_html_entities("&#x27;x&#x27;"), "'x'");
        assert_eq!(decode_html_entities("&#65;&#66;"), "AB");
        assert_eq!(decode_html_entities("không có entity"), "không có entity");
    }

    #[test]
    fn normalize_frame_key_bo_dau_cau_va_khoang_trang() {
        assert_eq!(
            normalize_frame_key("Jack Skellington (Base)"),
            "jackskellingtonbase"
        );
        assert_eq!(normalize_frame_key("jack skellington base"), "jackskellingtonbase");
        assert_eq!(normalize_frame_key("Tai mèo"), "taimèo");
    }

    #[test]
    fn frame_hash_of_file_chi_nhan_hash_32_hex() {
        assert_eq!(
            frame_hash_of_file("1_a_3c97a2d37f433a7913a1c7b7a735d000.png"),
            Some("3c97a2d37f433a7913a1c7b7a735d000".to_string())
        );
        assert_eq!(
            frame_hash_of_file("a_e81e1e612b7f8e117aab78bd93a7b13f.png"),
            Some("e81e1e612b7f8e117aab78bd93a7b13f".to_string())
        );
        assert_eq!(frame_hash_of_file("11_sakura.png"), None);
        assert_eq!(frame_hash_of_file("12_hologram_dragon.png"), None);
    }

    #[test]
    fn match_stk_category_theo_tu_khoa_muc_cu() {
        // Collection "Anime" trùng tên mục 1 → mục 1.
        assert_eq!(match_stk_category("Neko Dance", "Anime"), Some(1));
        // "Halloween" trùng tên mục 6 → mục 6.
        assert_eq!(match_stk_category("Pumpkin Party", "Halloween"), Some(6));
        // Từ khung trong mục: "Cat Ears" là khung mục 1.
        assert_eq!(match_stk_category("Cat Ears Deluxe", "Party"), Some(1));
        // Không trùng từ nào → None (tạo mục mới).
        assert_eq!(match_stk_category("Zqxj Wobble", "Zqxj Collection"), None);
    }

    #[test]
    fn new_category_icon_theo_collection() {
        assert_eq!(new_category_icon("Halloween Party"), "🎃");
        assert_eq!(new_category_icon("Anime World"), "🌸");
        assert_eq!(new_category_icon("Arcane"), "✨");
    }

    #[test]
    fn elwey_url_dung_dinh_dang() {
        assert_eq!(
            elwey_frame_url_cdn("e81e1e612b7f8e117aab78bd93a7b13f"),
            "https://cdn.discordapp.com/avatar-decoration-presets/a_e81e1e612b7f8e117aab78bd93a7b13f.png"
        );
        assert_eq!(
            elwey_frame_url_elwey("e81e1e612b7f8e117aab78bd93a7b13f"),
            "https://elwey.fr/assets/collectibles/avatar_decorations/a_e81e1e612b7f8e117aab78bd93a7b13f.png"
        );
    }

    #[test]
    fn stk_overlay_file_name_theo_mau_id_a_hash() {
        assert_eq!(
            stk_overlay_file_name(201, "e81e1e612b7f8e117aab78bd93a7b13f"),
            "201_a_e81e1e612b7f8e117aab78bd93a7b13f.png"
        );
        assert_eq!(
            stk_overlay_file_name(220, "fff53c484a7da03e67af8ea73b777654"),
            "220_a_fff53c484a7da03e67af8ea73b777654.png"
        );
    }
}
