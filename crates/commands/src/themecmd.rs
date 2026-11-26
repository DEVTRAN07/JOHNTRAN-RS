//! /theme — chọn ẢNH NỀN Aurora cho toàn bộ Canvas của bot.
//!
//! Port `plugins/commands/theme.js` + `core/canvas/themeBackgrounds.js`.
//! Quy ước: lệnh là `pub async fn run_theme(ctx: &CmdCtx<'_>) -> CmdReply`
//! (theo `lib.rs`); không spawn binary cho mỗi lệnh.
//!
//! - Lệnh chỉ chọn ẢNH NỀN, KHÔNG chọn màu: 3 ảnh Aurora Muse 01/02/03;
//!   màu thương hiệu Aurora Cyber cố định (brandTheme.js). File
//!   `core/canvas/menuPalette.js` là code JS chết (không file nào dùng),
//!   KHÔNG port thành bộ chọn màu.
//! - Lựa chọn lưu ở `theme/selection.json`, mặc định `"random"`; chỉ khi
//!   `mode: "manual"` mới khóa 1 ảnh (y hệt JS `resolveStoredSelection`).
//!   Thư viện ảnh nền + đọc/ghi selection là bản chuẩn DUY NHẤT đặt ở
//!   `canvas/src/theme.rs` (`canvas::theme`); file này chỉ giữ phần
//!   riêng của lệnh (parse lựa chọn, text/spec gallery, tải ảnh, chạy lệnh).
//! - Cú pháp: `theme [1|2|3|random|next|reset]` (+ các từ đồng nghĩa của JS:
//!   `rand`, `ngau-nhien`/`ngẫu nhiên`, `default`, `tiep`/`tiếp`,
//!   `ke-tiep`/`kế-tiếp`; khớp cả `key` 27/18/16 và tên file ảnh).
//! - Không tham số hoặc `help|list|show|gallery` → gửi thẻ gallery.
//! - Thẻ gallery vẽ qua `canvas::render_png` với spec đúng shape JS đưa
//!   cho `renderCanvas("theme", { current, backgrounds })`; renderer Rust
//!   (`canvas/src/render.rs`, arm `"theme"`) dùng `spec.current` và đọc
//!   ảnh từ đĩa, thiếu ảnh thì vẽ gradient Aurora + chữ chờ (như JS
//!   `renderThemeSettings`); render lỗi → trả text fallback như JS.
//! - Ảnh nền tải khi cần: file local hợp lệ (JPEG, ≤ 8MB) thì dùng luôn,
//!   không thì tải từ CDN với timeout 8.5s/lượt, tối đa 2 lượt, lưu atom
//!   (file tạm + rename); tải lỗi thì không thử lại trong 60s (như JS
//!   `failedUntil`). Lệnh KHÔNG chặn chờ tải: ảnh thiếu thì render
//!   fallback gradient, download chạy nền cho lần sau (như JS `prepare()`
//!   chỉ chờ tối đa 2200ms rồi vẽ tiếp).
//! - File PNG thẻ gallery ghi ra thư mục tạm rồi xóa sau 60s (như JS
//!   `cleanupLater`); role 2 do router kiểm tra trước khi gọi (registry
//!   đã có entry theme role 2).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

use canvas::theme::{BACKGROUNDS, ThemeBackground, read_selection, theme_dir, write_selection};

use crate::{CmdCtx, CmdReply};

// ── Hằng số (y hệt JS themeBackgrounds.js) ────────────────────────────────

/// Ảnh nền tối đa 8MB (JS `MAX_IMAGE_BYTES`).
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// Timeout tải 1 lượt: 8.5s (JS `DOWNLOAD_TIMEOUT_MS`).
pub const DOWNLOAD_TIMEOUT_MS: u64 = 8_500;
/// Sau khi tải lỗi, không thử lại trong 60s (JS `FAILURE_RETRY_MS`).
pub const FAILURE_RETRY_MS: u64 = 60_000;
/// User-Agent tải ảnh (JS `getBuffer` headers).
pub const DOWNLOAD_USER_AGENT: &str = "Mozilla/5.0 JOHNTRAN-JS Canvas";

/// 1 mục nền kèm cờ đang chọn (JS `getCurrent().backgrounds`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemeBackgroundEntry {
    pub id: &'static str,
    pub key: &'static str,
    pub name: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub selected: bool,
}

/// Lựa chọn hiện tại — đúng shape JS `getCurrent()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeCurrent {
    /// `"1" | "2" | "3" | "random"`.
    pub selected: String,
    pub random: bool,
    /// Tên ảnh đang chọn, hoặc `"Ngẫu nhiên · Aurora Mix"` khi random.
    pub name: String,
    pub backgrounds: Vec<ThemeBackgroundEntry>,
}

impl ThemeCurrent {
    fn from_selected(selected: &str) -> Self {
        let bg = BACKGROUNDS.iter().find(|b| b.id == selected);
        ThemeCurrent {
            selected: selected.to_string(),
            random: selected == "random",
            name: bg
                .map(|b| b.name.to_string())
                .unwrap_or_else(|| "Ngẫu nhiên · Aurora Mix".to_string()),
            backgrounds: BACKGROUNDS
                .iter()
                .map(|b| ThemeBackgroundEntry {
                    id: b.id,
                    key: b.key,
                    name: b.name,
                    file: b.file,
                    url: b.url,
                    selected: b.id == selected,
                })
                .collect(),
        }
    }
}

// ── Thư mục theme/ + selection.json: bản chuẩn ở `canvas::theme`
//    (`theme_dir`, `read_selection`, `resolve_stored_selection`,
//    `write_selection`) — file này chỉ gọi sang, không định nghĩa riêng.

/// Port JS `normalizeSelection`: đổi input thành id `"1"|"2"|"3"` hoặc
/// `"random"`; `None` = không hợp lệ. `current` là lựa chọn đang lưu
/// (dùng cho `next`: ảnh kế tiếp, quay vòng 3 → 1; `next` khi đang
/// random thì ra ảnh `"1"` — y hệt JS: `findIndex("random")` = -1).
pub fn normalize_selection(input: &str, current: &str) -> Option<String> {
    let value = input.trim().to_lowercase();
    if ["random", "rand", "ngau-nhien", "ngẫu nhiên", "reset", "default"]
        .contains(&value.as_str())
    {
        return Some("random".to_string());
    }
    if ["next", "tiep", "tiếp", "ke-tiep", "kế-tiếp"].contains(&value.as_str()) {
        let index = BACKGROUNDS
            .iter()
            .position(|b| b.id == current)
            .map(|i| i as i64)
            .unwrap_or(-1);
        let next = ((index + 1 + BACKGROUNDS.len() as i64) % BACKGROUNDS.len() as i64) as usize;
        return Some(BACKGROUNDS[next].id.to_string());
    }
    let found = BACKGROUNDS
        .iter()
        .find(|b| b.id == value || b.key == value || b.file == value);
    found.map(|b| b.id.to_string())
}

/// Lựa chọn hiện tại — đúng shape JS `getCurrent()`.
pub fn get_current(dir: &Path) -> ThemeCurrent {
    ThemeCurrent::from_selected(&read_selection(dir))
}

/// Port JS `setSelection`: chuẩn hóa input rồi ghi `selection.json`
/// (ghi atom + `mode` + `updatedAt` do `canvas::theme::write_selection`
/// làm). Lỗi: đúng câu JS.
pub fn set_selection(dir: &Path, input: &str) -> Result<ThemeCurrent, String> {
    let current = read_selection(dir);
    let selected = normalize_selection(input, &current).ok_or_else(|| {
        "Theme không hợp lệ. Dùng /theme, /theme 1, /theme 2, /theme 3, /theme random hoặc /theme next."
            .to_string()
    })?;

    write_selection(dir, &selected)?;
    Ok(ThemeCurrent::from_selected(&selected))
}

/// Danh sách nền — đúng shape JS `getBackgrounds()` (kèm URL).
pub fn get_backgrounds() -> Vec<ThemeBackground> {
    BACKGROUNDS.to_vec()
}

// ── Text + spec gallery ───────────────────────────────────────────────────

/// Port JS `buildText` (theme.js) — từng chữ, kể cả khoảng trắng đầu dòng.
pub fn build_theme_text(current: &ThemeCurrent) -> String {
    let mut lines: Vec<String> = vec![
        "🖼️ JOHNTRAN · PHOTO THEME LIBRARY".to_string(),
        format!("Nền hiện tại: {}", current.name),
        String::new(),
    ];
    for item in &current.backgrounds {
        lines.push(format!(
            "{}{}. {} — /theme {}",
            if item.selected { "✓ " } else { "  " },
            item.id,
            item.name,
            item.id
        ));
    }
    lines.push(String::new());
    lines.push("/theme random — chọn ngẫu nhiên mỗi ảnh".to_string());
    lines.push("/theme next — chuyển sang ảnh kế tiếp".to_string());
    lines.push("/theme reset — trở về chế độ ngẫu nhiên".to_string());
    lines.push(String::new());
    lines.push(
        "Ảnh nền nằm ở thư mục theme/. Các lớp kính/Aurora phía trên dùng độ trong suốt để giữ ảnh rõ mà chữ vẫn dễ đọc."
            .to_string(),
    );
    lines.join("\n")
}

/// Spec thẻ gallery — đúng shape JS đưa cho `renderCanvas("theme",
/// { current, backgrounds })`. Renderer Rust (`canvas`, arm `"theme"`)
/// đọc `current` (id `"1"|"2"|"3"` hoặc `"random"`); `backgrounds` và
/// `notice` kèm theo đúng shape JS (renderer hiện chưa dùng, để mở rộng).
pub fn theme_spec(current: &ThemeCurrent, notice: &str) -> Value {
    json!({
        "type": "theme",
        "current": current.selected,
        "notice": notice,
        "backgrounds": current.backgrounds.iter().map(|b| json!({
            "id": b.id,
            "key": b.key,
            "name": b.name,
            "file": b.file,
            "url": b.url,
            "selected": b.selected,
        })).collect::<Vec<_>>(),
    })
}

// ── Tải ảnh nền khi cần ────────────────────────────────────────────────────

fn failed_until_map() -> &'static Mutex<HashMap<String, Instant>> {
    static MAP: std::sync::OnceLock<Mutex<HashMap<String, Instant>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// JPEG thật: bắt đầu bằng FF D8 FF (JS `isJpeg`).
pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() > 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff
}

fn download_one<'a>(
    client: &'a reqwest::Client,
    bg: &'a ThemeBackground,
) -> impl std::future::Future<Output = Result<Vec<u8>, String>> + 'a {
    async move {
        let mut last_err = "không rõ nguyên nhân".to_string();
        // JS getBuffer retries: 1 → tối đa 2 lượt tải.
        for _attempt in 0..2 {
            match client
                .get(bg.url)
                .timeout(Duration::from_millis(DOWNLOAD_TIMEOUT_MS))
                .header(reqwest::header::USER_AGENT, DOWNLOAD_USER_AGENT)
                .header(
                    reqwest::header::ACCEPT,
                    "image/jpeg,image/webp,image/png,image/*;q=0.8",
                )
                .send()
                .await
            {
                Ok(resp) => {
                    if !resp.status().is_success() {
                        last_err = format!("HTTP {}", resp.status());
                        continue;
                    }
                    match resp.bytes().await {
                        Ok(bytes) => {
                            let bytes = bytes.to_vec();
                            if !is_jpeg(&bytes) || bytes.len() > MAX_IMAGE_BYTES {
                                return Err(
                                    "Ảnh nền không phải JPEG hợp lệ hoặc vượt quá 8MB".to_string()
                                );
                            }
                            return Ok(bytes);
                        }
                        Err(e) => last_err = e.to_string(),
                    }
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(last_err)
    }
}

/// Tải 1 ảnh nền vào `theme/<file>` khi cần — port JS `loadBackground`:
/// file local hợp lệ (JPEG, ≤ 8MB) thì dùng luôn, không tải; file hỏng
/// thì xóa rồi tải lại; tải lỗi thì không thử lại trong 60s. Trả đường
/// dẫn file ảnh trên đĩa.
pub async fn download_background(id: &str, dir: &Path) -> Result<PathBuf, String> {
    let bg = BACKGROUNDS
        .iter()
        .find(|b| b.id == id)
        .ok_or_else(|| format!("Không có ảnh nền id {id}"))?;

    if let Ok(until) = failed_until_map().lock() {
        if let Some(t) = until.get(bg.id) {
            if *t > Instant::now() {
                return Err(
                    "Ảnh nền tạm thời không tải được (đang chờ thử lại).".to_string(),
                );
            }
        }
    }

    let file_path = dir.join(bg.file);
    if let Ok(local) = std::fs::read(&file_path) {
        if is_jpeg(&local) && local.len() <= MAX_IMAGE_BYTES {
            return Ok(file_path);
        }
        // File hỏng/quá lớn: xóa rồi tải lại (như JS).
        let _ = std::fs::remove_file(&file_path);
    }

    let client = reqwest::Client::new();
    let result = download_one(&client, bg).await;
    match result {
        Ok(bytes) => {
            if let Err(e) = std::fs::create_dir_all(dir) {
                return Err(format!("Không thể lưu ảnh nền: {e}"));
            }
            let tmp_path = dir.join(format!(
                "{}.{}.{}.tmp",
                bg.file,
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ));
            let save = (|| -> std::io::Result<()> {
                std::fs::write(&tmp_path, &bytes)?;
                std::fs::rename(&tmp_path, &file_path)?;
                Ok(())
            })();
            match save {
                Ok(()) => {
                    // Ảnh vừa lên đĩa: xóa cache theme (nếu lần render
                    // trước đã miss) để lần render sau thấy ảnh ngay,
                    // không cần restart bot.
                    canvas::theme::invalidate_theme_photo_cache(bg.id);
                    Ok(file_path)
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp_path);
                    // Đối tác đã có file (ghi đồng thời): dùng file đó.
                    if file_path.is_file() {
                        Ok(file_path)
                    } else {
                        Err(format!("Không thể lưu ảnh nền: {e}"))
                    }
                }
            }
        }
        Err(e) => {
            if let Ok(mut map) = failed_until_map().lock() {
                map.insert(
                    bg.id.to_string(),
                    Instant::now() + Duration::from_millis(FAILURE_RETRY_MS),
                );
            }
            Err(format!("Không tải được {}: {e}", bg.file))
        }
    }
}

/// Tải nền cho 1 definition bất kỳ — chỉ dùng trong test (URL giả).
#[cfg(test)]
async fn download_background_for(bg: &ThemeBackground, dir: &Path) -> Result<PathBuf, String> {
    let file_path = dir.join(bg.file);
    if let Ok(local) = std::fs::read(&file_path) {
        if is_jpeg(&local) && local.len() <= MAX_IMAGE_BYTES {
            return Ok(file_path);
        }
        let _ = std::fs::remove_file(&file_path);
    }
    let client = reqwest::Client::new();
    let bytes = download_one(&client, bg).await?;
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu ảnh nền: {e}"));
    }
    let tmp_path = dir.join(format!("{}.{}.tmp", bg.file, std::process::id()));
    if std::fs::write(&tmp_path, &bytes).is_err()
        || std::fs::rename(&tmp_path, &file_path).is_err()
    {
        let _ = std::fs::remove_file(&tmp_path);
        return Err("Không thể lưu ảnh nền".to_string());
    }
    canvas::theme::invalidate_theme_photo_cache(bg.id);
    Ok(file_path)
}

// ── Lệnh /theme ──────────────────────────────────────────────────────────

/// Xóa file PNG thẻ gallery sau 60s (như JS `cleanupLater`).
fn cleanup_later(path: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let _ = std::fs::remove_file(&path);
    });
}

/// Điểm vào duy nhất của /theme (role 2 do router kiểm tra trước).
/// - Không tham số / `help|list|show|gallery` → thẻ gallery (không notice).
/// - Lựa chọn hợp lệ → lưu selection, gửi thẻ gallery kèm notice.
/// - Lựa chọn sai → text lỗi y hệt JS.
/// - Ảnh nền thiếu trên đĩa thì tải nền cho lần sau, không chặn lệnh:
///   renderer vẽ gradient Aurora thay ảnh (như JS).
pub async fn run_theme(ctx: &CmdCtx<'_>) -> CmdReply {
    let dir = theme_dir();
    let input = ctx
        .args
        .first()
        .map(|a| a.trim().to_string())
        .unwrap_or_default();

    let (current, notice) =
        if input.is_empty() || ["help", "list", "show", "gallery"].contains(&input.to_lowercase().as_str()) {
            (get_current(&dir), String::new())
        } else {
            match set_selection(&dir, &input) {
                Ok(current) => {
                    let notice = if current.random {
                        "✅ Đã bật chế độ nền ảnh ngẫu nhiên cho tất cả Canvas.".to_string()
                    } else {
                        format!("✅ Đã chọn {} làm nền chung cho tất cả Canvas.", current.name)
                    };
                    (current, notice)
                }
                Err(msg) => {
                    return CmdReply::Text(format!(
                        "❌ {msg}\nDùng /theme để xem thư viện ảnh nền."
                    ));
                }
            }
        };

    // Ảnh thiếu trên đĩa → tải rồi CHỜ tối đa ~2s (như JS prepare()
    // chờ tối đa 2200ms) rồi mới render gallery lần đầu, để lần /theme
    // đầu đã có thể thấy ảnh thật thay vì gradient chờ. Hết 2s mà chưa
    // xong thì render luôn (gradient), download nền vẫn chạy tiếp và
    // lần sau có ảnh nhờ invalidate cache — lệnh không bao giờ bị chặn
    // quá 2s vì ảnh.
    let mut handles = Vec::new();
    for bg in &current.backgrounds {
        let path = dir.join(bg.file);
        if !path.is_file() {
            let dir_clone = dir.clone();
            let id = bg.id.to_string();
            handles.push(tokio::spawn(async move {
                let _ = download_background(&id, &dir_clone).await;
            }));
        }
    }
    if !handles.is_empty() {
        let wait = async {
            for h in handles {
                let _ = h.await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(2000), wait).await;
    }

    let spec = theme_spec(&current, &notice);
    // Render trên blocking pool (không chặn executor async).
    match super::syscmds::render_png_temp("theme", ctx.thread_id, spec).await {
        Ok(path) => {
            cleanup_later(path.clone());
            CmdReply::Attachment { text: notice, file: path }
        }
        Err(e) => CmdReply::Text(fallback_text(&notice, &current, &e)),
    }
}

/// Text dự phòng khi vẽ thẻ gallery lỗi — đúng nhánh `catch` của JS:
/// `[notice, buildText].filter(Boolean).join("\n\n")`.
fn fallback_text(notice: &str, current: &ThemeCurrent, _err: &str) -> String {
    let text = build_theme_text(current);
    if notice.is_empty() {
        text
    } else {
        format!("{notice}\n\n{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Chỉ dùng trong test (import ở top-level sẽ bị warning unused khi
    // build không kèm test).
    use canvas::theme::{SELECTION_FILE_NAME, iso_from_unix, resolve_stored_selection};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_theme_dir() -> PathBuf {
        let n = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "jt-theme-test-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        dir
    }

    fn ctx_for_test(args: Vec<String>) -> CmdCtx<'static> {
        let config = Box::leak(Box::new(config::Config::default()));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-theme-test-store.json"),
        }));
        CmdCtx::new(
            "123",
            true,
            "100",
            args,
            config,
            thread_store,
            None,
            std::time::Instant::now(),
            crate::EventFields::default(),
        )
    }

    // ── normalize_selection ──

    #[test]
    fn chon_anh_theo_id_key_file() {
        assert_eq!(normalize_selection("1", "random").as_deref(), Some("1"));
        assert_eq!(normalize_selection("2", "random").as_deref(), Some("2"));
        assert_eq!(normalize_selection("3", "random").as_deref(), Some("3"));
        // key 27/18/16
        assert_eq!(normalize_selection("27", "random").as_deref(), Some("1"));
        assert_eq!(normalize_selection("18", "random").as_deref(), Some("2"));
        assert_eq!(normalize_selection("16", "random").as_deref(), Some("3"));
        // tên file
        assert_eq!(
            normalize_selection("hinh-nen-gai-xinh-sexy-18.jpg", "random").as_deref(),
            Some("2")
        );
        // khoảng trắng + hoa thường
        assert_eq!(normalize_selection("  2  ", "random").as_deref(), Some("2"));
    }

    #[test]
    fn random_va_tu_dong_nghia() {
        for w in ["random", "rand", "ngau-nhien", "ngẫu nhiên", "reset", "default", "RANDOM", "Reset"] {
            assert_eq!(
                normalize_selection(w, "2").as_deref(),
                Some("random"),
                "từ {w} phải ra random"
            );
        }
    }

    #[test]
    fn next_quay_vong_va_tu_dong_nghia() {
        assert_eq!(normalize_selection("next", "1").as_deref(), Some("2"));
        assert_eq!(normalize_selection("next", "2").as_deref(), Some("3"));
        assert_eq!(normalize_selection("next", "3").as_deref(), Some("1"));
        // Đang random: findIndex = -1 → ảnh 1 (y hệt JS).
        assert_eq!(normalize_selection("next", "random").as_deref(), Some("1"));
        for w in ["tiep", "tiếp", "ke-tiep", "kế-tiếp", "NEXT"] {
            assert_eq!(
                normalize_selection(w, "1").as_deref(),
                Some("2"),
                "từ {w} phải ra next"
            );
        }
    }

    #[test]
    fn lua_chon_sai_tra_none() {
        for w in ["", "9", "0", "xyz", "mau-do", "blue", "4"] {
            assert_eq!(normalize_selection(w, "random"), None, "từ {w:?} phải sai");
        }
    }

    // ── resolve_stored_selection / read / set ──

    #[test]
    fn resolve_chi_manual_moi_khoa() {
        assert_eq!(
            resolve_stored_selection(&json!({"selected": "2", "mode": "manual"})),
            "2"
        );
        // mode random → random dù selected là số.
        assert_eq!(
            resolve_stored_selection(&json!({"selected": "2", "mode": "random"})),
            "random"
        );
        // Không có mode (lựa chọn cũ) → nâng cấp về random.
        assert_eq!(
            resolve_stored_selection(&json!({"selected": "2"})),
            "random"
        );
        // manual nhưng id không tồn tại → random.
        assert_eq!(
            resolve_stored_selection(&json!({"selected": "9", "mode": "manual"})),
            "random"
        );
        // Không có selected → random.
        assert_eq!(resolve_stored_selection(&json!({})), "random");
    }

    #[test]
    fn doc_ghi_selection_vong_tron() {
        let dir = fresh_theme_dir();
        // Chưa có file → random.
        assert_eq!(read_selection(&dir), "random");
        // Ghi 2 → đọc lại 2, file đúng schema JS.
        let cur = set_selection(&dir, "2").expect("set 2");
        assert_eq!(cur.selected, "2");
        assert!(!cur.random);
        assert_eq!(cur.name, "Aurora Muse 02");
        let raw = std::fs::read_to_string(dir.join(SELECTION_FILE_NAME)).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["selected"], "2");
        assert_eq!(v["mode"], "manual");
        assert!(v["updatedAt"].as_str().unwrap().ends_with('Z'));
        assert_eq!(read_selection(&dir), "2");
        // next từ 2 → 3.
        let cur = set_selection(&dir, "next").expect("set next");
        assert_eq!(cur.selected, "3");
        // reset → random.
        let cur = set_selection(&dir, "reset").expect("set reset");
        assert!(cur.random);
        assert_eq!(cur.name, "Ngẫu nhiên · Aurora Mix");
        assert_eq!(read_selection(&dir), "random");
        // File JSON hỏng → random (không panic).
        std::fs::write(dir.join(SELECTION_FILE_NAME), "{hong").unwrap();
        assert_eq!(read_selection(&dir), "random");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_selection_sai_bao_dung_cau_js() {
        let dir = fresh_theme_dir();
        let err = set_selection(&dir, "mau-xanh").unwrap_err();
        assert_eq!(
            err,
            "Theme không hợp lệ. Dùng /theme, /theme 1, /theme 2, /theme 3, /theme random hoặc /theme next."
        );
        // File không bị ghi.
        assert!(!dir.join(SELECTION_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── build_theme_text / theme_spec ──

    #[test]
    fn build_text_dung_tung_dong_js() {
        let dir = fresh_theme_dir();
        set_selection(&dir, "2").unwrap();
        let cur = get_current(&dir);
        let text = build_theme_text(&cur);
        let expected = [
            "🖼️ JOHNTRAN · PHOTO THEME LIBRARY",
            "Nền hiện tại: Aurora Muse 02",
            "",
            "  1. Aurora Muse 01 — /theme 1",
            "✓ 2. Aurora Muse 02 — /theme 2",
            "  3. Aurora Muse 03 — /theme 3",
            "",
            "/theme random — chọn ngẫu nhiên mỗi ảnh",
            "/theme next — chuyển sang ảnh kế tiếp",
            "/theme reset — trở về chế độ ngẫu nhiên",
            "",
            "Ảnh nền nằm ở thư mục theme/. Các lớp kính/Aurora phía trên dùng độ trong suốt để giữ ảnh rõ mà chữ vẫn dễ đọc.",
        ]
        .join("\n");
        assert_eq!(text, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_text_khi_random() {
        let cur = ThemeCurrent::from_selected("random");
        let text = build_theme_text(&cur);
        assert!(text.contains("Nền hiện tại: Ngẫu nhiên · Aurora Mix"));
        assert!(text.contains("  1. Aurora Muse 01 — /theme 1"));
        assert!(!text.contains('✓'));
    }

    #[test]
    fn theme_spec_dung_shape_js() {
        let cur = ThemeCurrent::from_selected("3");
        let spec = theme_spec(&cur, "✅ Đã chọn Aurora Muse 03 làm nền chung cho tất cả Canvas.");
        assert_eq!(spec["type"], "theme");
        assert_eq!(spec["current"], "3");
        assert_eq!(
            spec["notice"],
            "✅ Đã chọn Aurora Muse 03 làm nền chung cho tất cả Canvas."
        );
        let bgs = spec["backgrounds"].as_array().unwrap();
        assert_eq!(bgs.len(), 3);
        assert_eq!(bgs[0]["id"], "1");
        assert_eq!(bgs[0]["url"], BACKGROUNDS[0].url);
        assert_eq!(bgs[2]["selected"], true);
        assert_eq!(bgs[0]["selected"], false);
    }

    // ── is_jpeg / ISO ──

    #[test]
    fn is_jpeg_chi_nhan_ff_d8_ff() {
        assert!(is_jpeg(&[0xff, 0xd8, 0xff, 0xe0, 0x00]));
        assert!(!is_jpeg(&[0x89, 0x50, 0x4e, 0x47])); // PNG
        assert!(!is_jpeg(&[0xff, 0xd8])); // quá ngắn
        assert!(!is_jpeg(&[]));
    }

    #[test]
    fn iso_utc_dung_moc_biet() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00.000Z");
        // 1764003600 = 2025-11-25 00:00 +07 = 2025-11-24 17:00 UTC.
        assert_eq!(iso_from_unix(1_764_003_600), "2025-11-24T17:00:00.000Z");
        assert_eq!(iso_from_unix(1_700_000_000), "2023-11-14T22:13:20.000Z");
    }

    // ── download_background (đường local, không mạng) ──

    #[tokio::test]
    async fn download_dung_file_local_hop_le() {
        let dir = fresh_theme_dir();
        // File JPEG hợp lệ có sẵn → trả đường dẫn, không tải.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.extend_from_slice(&[0u8; 100]);
        std::fs::write(dir.join(BACKGROUNDS[0].file), &jpeg).unwrap();
        let got = download_background("1", &dir).await.expect("phải dùng file local");
        assert_eq!(got, dir.join(BACKGROUNDS[0].file));
        // File quá lớn (>8MB) thì không dùng (sẽ tải lại → lỗi mạng nhanh
        // vì URL thật; test này chỉ kiểm tra is_jpeg + giới hạn qua
        // download_background_for với URL giả bên dưới).
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn download_loi_nhanh_voi_url_khong_toi_duoc() {
        let dir = fresh_theme_dir();
        let fake = ThemeBackground {
            id: "x",
            key: "x",
            name: "Fake",
            file: "fake.jpg",
            url: "http://127.0.0.1:9/khong-co.jpg",
        };
        let err = download_background_for(&fake, &dir)
            .await
            .unwrap_err();
        // Lỗi kết nối (không phải lỗi validate JPEG) — chứng tỏ đã thử tải.
        assert!(!err.contains("JPEG"), "lỗi phải là lỗi mạng, got: {err}");
        assert!(!dir.join("fake.jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn download_file_local_hong_bi_xoa_roi_tai_lai() {
        let dir = fresh_theme_dir();
        // File local không phải JPEG → bị xóa, rồi tải lại (URL giả → lỗi).
        std::fs::write(dir.join("fake.jpg"), b"khong phai jpeg").unwrap();
        let fake = ThemeBackground {
            id: "x",
            key: "x",
            name: "Fake",
            file: "fake.jpg",
            url: "http://127.0.0.1:9/khong-co.jpg",
        };
        assert!(download_background_for(&fake, &dir).await.is_err());
        assert!(!dir.join("fake.jpg").exists(), "file hỏng phải bị xóa");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── run_theme (cần canvas biên dịch được) ──

    #[tokio::test]
    async fn run_theme_gallery_va_chon_anh() {
        let dir = fresh_theme_dir();
        std::env::set_var("JT_THEME_DIR", dir.to_str().unwrap());
        // Đặt sẵn 3 ảnh JPEG giả hợp lệ để renderer có ảnh thật.
        for bg in BACKGROUNDS {
            let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
            jpeg.extend_from_slice(&[0x11u8; 500]);
            std::fs::write(dir.join(bg.file), &jpeg).unwrap();
        }

        // Không tham số → thẻ gallery, notice rỗng.
        let ctx = ctx_for_test(vec![]);
        let reply = run_theme(&ctx).await;
        let file = match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(text, "");
                assert!(file.exists(), "PNG thẻ phải được ghi ra file");
                assert_eq!(file.extension().and_then(|e| e.to_str()), Some("png"));
                file
            }
            other => panic!("gallery phải trả Attachment, got {:?}", std::mem::discriminant(&other)),
        };
        let _ = std::fs::remove_file(&file);

        // /theme 2 → notice đúng JS + thẻ gallery.
        let ctx = ctx_for_test(vec!["2".to_string()]);
        let reply = run_theme(&ctx).await;
        match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(
                    text,
                    "✅ Đã chọn Aurora Muse 02 làm nền chung cho tất cả Canvas."
                );
                assert!(file.exists());
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("theme 2 phải trả Attachment"),
        }
        assert_eq!(read_selection(&dir), "2");

        // /theme random → notice ngẫu nhiên.
        let ctx = ctx_for_test(vec!["random".to_string()]);
        let reply = run_theme(&ctx).await;
        match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(
                    text,
                    "✅ Đã bật chế độ nền ảnh ngẫu nhiên cho tất cả Canvas."
                );
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("theme random phải trả Attachment"),
        }
        assert_eq!(read_selection(&dir), "random");

        // /theme sai → text lỗi đúng JS.
        let ctx = ctx_for_test(vec!["mau-xanh".to_string()]);
        let reply = run_theme(&ctx).await;
        match reply {
            CmdReply::Text(t) => assert_eq!(
                t,
                "❌ Theme không hợp lệ. Dùng /theme, /theme 1, /theme 2, /theme 3, /theme random hoặc /theme next.\nDùng /theme để xem thư viện ảnh nền."
            ),
            _ => panic!("theme sai phải trả Text"),
        }

        std::env::remove_var("JT_THEME_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
