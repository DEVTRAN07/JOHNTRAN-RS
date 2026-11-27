// Port từ core/music/command.js — chỉ phần parse args / điều hướng,
// không phụ thuộc Zalo API. Phần gửi tin / render canvas vẫn do bot Node
// hoặc john-tran gọi qua JSON, giữ nguyên contract cũ.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicAction {
    /// Tìm bài mới: query + quality (128 hoặc 320).
    Search { query: String, quality: Option<i64> },
    /// Chọn bài theo số thứ tự (1-based, như người dùng gõ).
    Pick(usize),
    Next,
    Prev,
    Close,
    Usage,
}

/// Tách quality ra khỏi args, giống parseOptions() bản JS:
/// `128` / `320` trần, hoặc `-q 128` / `--quality 320`.
/// Trả về (args còn lại, quality).
pub fn parse_options(args: &[String]) -> (Vec<String>, Option<i64>) {
    let mut quality: Option<i64> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "128" || a == "320" {
            quality = a.parse().ok();
        } else if a.eq_ignore_ascii_case("-q") || a.eq_ignore_ascii_case("--quality") {
            if let Some(next) = args.get(i + 1) {
                if next == "128" || next == "320" {
                    quality = next.parse().ok();
                    i += 1;
                }
            }
        } else {
            rest.push(a.clone());
        }
        i += 1;
    }
    (rest, quality)
}

pub fn parse_args(args: &[String]) -> MusicAction {
    if args.is_empty() {
        return MusicAction::Usage;
    }
    let (rest, quality) = parse_options(args);
    if rest.is_empty() {
        return MusicAction::Usage;
    }
    let first = rest[0].trim().to_string();

    // Chọn bài theo số: 1-2 chữ số, như bản JS `/^\d{1,2}$/`.
    if first.len() <= 2 && first.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(n) = first.parse::<usize>() {
            if n >= 1 {
                return MusicAction::Pick(n);
            }
        }
    }

    let nav = first.to_lowercase();
    match nav.as_str() {
        "next" => return MusicAction::Next,
        "prev" | "previous" | "back" => return MusicAction::Prev,
        "out" | "exit" | "close" => return MusicAction::Close,
        _ => {}
    }

    // Còn lại là query tìm kiếm.
    let query = rest.join(" ").trim().to_string();
    if query.is_empty() {
        return MusicAction::Usage;
    }
    MusicAction::Search { query, quality }
}

pub fn usage_text(provider_name: &str, provider_label: &str, prefix: &str) -> String {
    format!(
        "Nhạc • {provider_label}\nBài nhiều người nghe nhất lên đầu\nCách dùng:\n{prefix}{provider_name} <từ khóa> — tìm bài\n{prefix}{provider_name} <số> — tải bài đã tìm\n{prefix}{provider_name} next | prev — chuyển trang\n{prefix}{provider_name} out — đóng danh sách"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pick() {
        assert_eq!(
            parse_args(&["2".to_string()]),
            MusicAction::Pick(2)
        );
    }

    #[test]
    fn parse_search_with_quality() {
        assert_eq!(
            parse_args(&["Sơn".to_string(), "Tùng".to_string(), "320".to_string()]),
            MusicAction::Search {
                query: "Sơn Tùng".to_string(),
                quality: Some(320)
            }
        );
    }

    #[test]
    fn parse_options_tach_quality_khoi_query() {
        // `/scl see tình 320` → query "see tình", quality 320.
        assert_eq!(
            parse_options(&[
                "see".to_string(),
                "tình".to_string(),
                "320".to_string()
            ]),
            (
                vec!["see".to_string(), "tình".to_string()],
                Some(320)
            )
        );
        // `/scl <từ khóa> -q 128` và `--quality 320`.
        assert_eq!(
            parse_options(&["a".to_string(), "-q".to_string(), "128".to_string()]),
            (vec!["a".to_string()], Some(128))
        );
        assert_eq!(
            parse_options(&[
                "a".to_string(),
                "--quality".to_string(),
                "320".to_string()
            ]),
            (vec!["a".to_string()], Some(320))
        );
        // Chỉ quality, không query → rest rỗng (router trả thẻ usage).
        assert_eq!(
            parse_options(&["320".to_string()]),
            (Vec::<String>::new(), Some(320))
        );
        assert_eq!(
            parse_options(&["-q".to_string(), "128".to_string()]),
            (Vec::<String>::new(), Some(128))
        );
    }

    #[test]
    fn parse_next_prev_out() {
        assert_eq!(parse_args(&["next".to_string()]), MusicAction::Next);
        assert_eq!(parse_args(&["prev".to_string()]), MusicAction::Prev);
        assert_eq!(parse_args(&["out".to_string()]), MusicAction::Close);
    }
}
