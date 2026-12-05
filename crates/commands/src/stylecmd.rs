//! /style — chọn bộ card Classic/NEXUS, 8 style NEXUS, 7 menu Classic và 2 mẫu thông báo THEO NHÓM.
//!
//! User chốt 2026-11-27 ~16:27–16:41 (xem style-spec.md):
//! - `/style` (không args) → thẻ CARD Canvas picker: 7 mẫu menu + 2 mẫu tb
//!   nằm trong card để chọn, KHÔNG trả text trơn.
//! - `/style menu [1-7]` (+ `random|next|reset`; reset = về 1 Aurora),
//!   `/style tb [1|2]`. Args sai → 1 dòng hướng dẫn ngắn.
//! - Chọn THEO NHÓM, lưu bền. Chỉ QTV Bot và Admin đổi được; người
//!   thường gõ thì báo không có quyền (dùng mẫu tb đang chọn của nhóm).
//!
//! Mẫu menu (hợp đồng với worker canvas):
//! 1 = Aurora hiện tại (mặc định), 2 = Classic Modern Grid,
//! 3 = Aurora Cyber HUD V2, 4 = Frosted Glass Welcome,
//! 5 = Pastel Neumorphic, 6 = Starry Night Cyber Glass,
//! 7 = Aurora Flat (nâng cấp từ Aurora: nền phẳng + chữ cố định).
//! Mẫu tb: 1 = Thẻ RTF Hiện Đại, 2 = Minimalist Capsule 1 dòng (mặc định).
//!
//! Lưu trữ: file riêng theo nhóm `style/<thread_id>.json`
//! (`{menuStyle, tbStyle, updatedAt}`), theo đúng mẫu
//! `theme/selection.json` của /theme (`canvas::theme::write_selection`
//! ghi atom tmp+rename) — KHÔNG lưu global như theme (style là theo
//! nhóm), KHÔNG ghi vào ThreadData (tránh đụng track anti đang dùng
//! ThreadStore). `thread_id` chỉ giữ ký tự an toàn cho tên file.
//!
//! 2 mẫu tb — helper [`format_alert`]:
//! - tb 2 (mặc định): 1 dòng gọn.
//! - tb 1: thẻ nhiều tầng (khối có khung). "Tự hủy 8s" của tb 1 ĐÃ LÀM:
//!   câu chặn tb 1 gửi dạng thẻ Canvas (`render_png_temp("tb", ...)`)
//!   qua `CmdReply::AttachmentRecall { recall_secs: 8 }` — router chuyển
//!   sang `Reply::AttachmentRecall`, listen.rs hẹn `undo_message` sau
//!   khi gửi xong (dùng id tin đã gửi, xem `schedule_recall_after`).
//!   tb 2 giữ 1 dòng text như trước.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use canvas::style_picker::{
    clamp_menu_style, clamp_tb_style, menu_style_meta, render_style_picker_jpeg, tb_style_meta,
};
use canvas::theme::iso_from_unix;

use crate::{CmdCtx, CmdReply};

/// Mẫu menu mặc định: 1 = Aurora hiện tại.
pub const DEFAULT_MENU_STYLE: u8 = 1;
/// Mẫu tb mặc định: 2 = Minimalist Capsule 1 dòng.
pub const DEFAULT_TB_STYLE: u8 = 2;
/// Bộ card NEXUS tắt mặc định để không thay đổi card hiện tại.
pub const DEFAULT_NEXUS_STYLE: u8 = 1;

/// Hướng dẫn ngắn 1 dòng khi gõ sai cú pháp.
pub const STYLE_USAGE: &str =
    "Dùng /style để xem mẫu. NEXUS toàn bộ: /style menu nexus (hoặc /style pack nexus). Style NEXUS: /style nexus 1-8|random|next|reset. Classic: /style pack classic hoặc /style menu 1-7. Thông báo: /style tb 1|2.";

/// Lựa chọn style của 1 nhóm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupStyle {
    pub menu_style: u8,
    pub tb_style: u8,
    /// true = dùng bộ card NEXUS; false = giữ bộ card cũ.
    pub nexus_pack: bool,
    /// Preset 1..=8 của bộ NEXUS, độc lập với menu_style Classic.
    pub nexus_style: u8,
}

impl Default for GroupStyle {
    fn default() -> Self {
        GroupStyle {
            menu_style: DEFAULT_MENU_STYLE,
            tb_style: DEFAULT_TB_STYLE,
            nexus_pack: false,
            nexus_style: DEFAULT_NEXUS_STYLE,
        }
    }
}

// ── Thư mục style/ + file theo nhóm ───────────────────────────────────────

/// Tìm thư mục `style/` — biến môi trường `JT_STYLE_DIR`/`STYLE_DIR`
/// trước, rồi đi ngược từ thư mục làm việc (tối đa 8 cấp) tìm thư mục
/// `style/` có sẵn; không thấy thì dùng `<cwd>/style` (ghi selection sẽ
/// tạo thư mục này). Cùng mẫu với `canvas::theme::theme_dir`.
pub fn style_dir() -> PathBuf {
    if let Ok(d) = std::env::var("JT_STYLE_DIR").or_else(|_| std::env::var("STYLE_DIR")) {
        let d = d.trim();
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..8 {
        let cand = dir.join("style");
        if cand.is_dir() {
            return cand;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("style")
}

/// Chỉ giữ ký tự an toàn cho tên file (thread id Zalo toàn chữ số, nhưng
/// chặn mọi `../` nếu id lạ lọt vào).
fn safe_thread_id(thread_id: &str) -> String {
    let kept: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if kept.is_empty() {
        "unknown".to_string()
    } else {
        kept
    }
}

fn style_file(dir: &Path, thread_id: &str) -> PathBuf {
    dir.join(format!("{}.json", safe_thread_id(thread_id)))
}

/// Đọc lựa chọn của nhóm — file thiếu/hỏng/số ngoài khoảng → mặc định
/// (menu 1, tb 2); field nào hợp lệ thì giữ, field kia về mặc định.
pub fn read_group_style(dir: &Path, thread_id: &str) -> GroupStyle {
    let raw = match std::fs::read_to_string(style_file(dir, thread_id)) {
        Ok(t) => t,
        Err(_) => return GroupStyle::default(),
    };
    let v: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return GroupStyle::default(),
    };
    GroupStyle {
        menu_style: v
            .get("menuStyle")
            .and_then(|x| x.as_u64())
            .map(|n| clamp_menu_style(n as u8))
            .unwrap_or(DEFAULT_MENU_STYLE),
        tb_style: v
            .get("tbStyle")
            .and_then(|x| x.as_u64())
            .map(|n| clamp_tb_style(n as u8))
            .unwrap_or(DEFAULT_TB_STYLE),
        // File style cũ không có cardPack → mặc định Classic, giữ nguyên hành vi cũ.
        nexus_pack: v
            .get("cardPack")
            .and_then(|x| x.as_str())
            .map(|x| x.eq_ignore_ascii_case("nexus"))
            .unwrap_or(false),
        nexus_style: v
            .get("nexusStyle")
            .and_then(|x| x.as_u64())
            .map(|n| canvas::menu_style::clamp_nexus_style(n as u8))
            .unwrap_or(DEFAULT_NEXUS_STYLE),
    }
}

/// Ghi lựa chọn của nhóm (atom: file tạm + rename, như `write_selection`
/// của theme). Lỗi ghi trả câu lỗi để lệnh báo lại.
pub fn write_group_style(dir: &Path, thread_id: &str, style: GroupStyle) -> Result<(), String> {
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(format!("Không thể lưu style: {e}"));
    }
    let path = style_file(dir, thread_id);
    let tmp_path = dir.join(format!(
        "{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("style"),
        std::process::id()
    ));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = json!({
        "menuStyle": style.menu_style,
        "tbStyle": style.tb_style,
        "cardPack": if style.nexus_pack { "nexus" } else { "classic" },
        "nexusStyle": canvas::menu_style::clamp_nexus_style(style.nexus_style),
        "updatedAt": iso_from_unix(now),
    });
    let write_result = (|| -> std::io::Result<()> {
        std::fs::write(
            &tmp_path,
            serde_json::to_string_pretty(&body).unwrap_or_else(|_| "{}".to_string()),
        )?;
        std::fs::rename(&tmp_path, &path)?;
        Ok(())
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(format!("Không thể lưu style: {e}"))
        }
    }
}

// ── Chuẩn hóa args ────────────────────────────────────────────────────────

/// Port mẫu `normalize_selection` của /theme cho menu:
/// `"1".."7"` → số đó; `random|rand|ngau-nhien|ngẫu nhiên` → số ngẫu
/// nhiên 1..=7; `next|tiep|tiếp|ke-tiep|kế-tiếp` → mẫu kế tiếp, quay
/// vòng 7 → 1; `reset|default` → 1 (Aurora). `None` = không hợp lệ.
pub fn normalize_menu_selection(input: &str, current: u8) -> Option<u8> {
    let value = input.trim().to_lowercase();
    if ["random", "rand", "ngau-nhien", "ngẫu nhiên"].contains(&value.as_str()) {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        return Some((n % 7) as u8 + 1);
    }
    if ["next", "tiep", "tiếp", "ke-tiep", "kế-tiếp"].contains(&value.as_str()) {
        let cur = clamp_menu_style(current);
        return Some(if cur >= 7 { 1 } else { cur + 1 });
    }
    if ["reset", "default"].contains(&value.as_str()) {
        return Some(DEFAULT_MENU_STYLE);
    }
    if value.len() == 1 {
        if let Some(n) = value.chars().next().and_then(|c| c.to_digit(10)) {
            if (1..=7).contains(&n) {
                return Some(n as u8);
            }
        }
    }
    None
}

/// Chuẩn hóa lựa chọn tb: chỉ `"1"|"2"` (spec không có random/next/reset
/// cho tb). `None` = không hợp lệ.
/// Chuẩn hóa style NEXUS: 1..=8, random, next, reset.
pub fn normalize_nexus_selection(input: &str, current: u8) -> Option<u8> {
    let value = input.trim().to_lowercase();
    if ["random", "rand", "ngau-nhien", "ngẫu nhiên"].contains(&value.as_str()) {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        return Some((n % 8) as u8 + 1);
    }
    if ["next", "tiep", "tiếp", "ke-tiep", "kế-tiếp"].contains(&value.as_str()) {
        let cur = canvas::menu_style::clamp_nexus_style(current);
        return Some(if cur >= 8 { 1 } else { cur + 1 });
    }
    if ["reset", "default"].contains(&value.as_str()) {
        return Some(DEFAULT_NEXUS_STYLE);
    }
    if value.len() == 1 {
        if let Some(n) = value.chars().next().and_then(|c| c.to_digit(10)) {
            if (1..=8).contains(&n) {
                return Some(n as u8);
            }
        }
    }
    None
}

/// Chuẩn hóa lựa chọn tb: chỉ "1" hoặc "2"; None = không hợp lệ.
pub fn normalize_tb_selection(input: &str) -> Option<u8> {
    match input.trim() {
        "1" => Some(1),
        "2" => Some(2),
        _ => None,
    }
}

// ── 2 mẫu tb ──────────────────────────────────────────────────────────────

/// Format 1 tin alert/quyền hạn theo mẫu tb của nhóm:
/// - tb 1 "Thẻ RTF Hiện Đại": khối nhiều tầng có khung.
/// - tb 2 "Minimalist Capsule" (mặc định): 1 dòng gọn.
/// `text` là nội dung (không kèm tag — tag/JOHNTRAN do track khác gắn).
pub fn format_alert(tb_style: u8, text: &str) -> String {
    match clamp_tb_style(tb_style) {
        1 => {
            let inner = text.lines().collect::<Vec<_>>().join("\n│ ");
            format!("┌─────────────────────────────┐\n│ {inner}\n└─────────────────────────────┘")
        }
        _ => text.to_string(),
    }
}

/// Câu báo không có quyền, format theo mẫu tb đang chọn của nhóm.
pub fn format_denied(tb_style: u8) -> String {
    format_alert(tb_style, "🚫 Bạn không có quyền sử dụng lệnh này.")
}

// ── Spec thẻ picker + text fallback ───────────────────────────────────────

/// Spec thẻ picker — đúng shape `canvas::style_picker::render_style_picker`
/// đọc (`type`, `menuStyle`, `tbStyle`, `notice`).
pub fn style_picker_spec(style: GroupStyle, notice: &str) -> Value {
    json!({
        "type": "style-picker",
        "menuStyle": style.menu_style,
        "tbStyle": style.tb_style,
        "cardPack": if style.nexus_pack { "nexus" } else { "classic" },
        "nexusStyle": canvas::menu_style::clamp_nexus_style(style.nexus_style),
        "notice": notice,
    })
}

/// Nhét cờ Flat vào spec khi nhóm đã chọn mẫu 7 "Aurora Flat" — cùng
/// đường với `run_menu`/`with_menu_style` (đọc style nhóm đã lưu rồi
/// nhét vào spec trước khi render), chỉ khác token: các họ card ngoài
/// menu (media-card, mybank, tutien hoso) bật Flat qua `"flat": true`
/// (xem `canvas::menu_style::flat_enabled`), không qua `"menuStyle"`.
/// Nhóm chọn mẫu 1..=6 (hoặc chưa chọn gì) → spec giữ nguyên.
/// Không đổi hành vi style 1..=6.
pub fn with_flat_for_group(spec: Value, thread_id: &str) -> Value {
    with_flat_for_group_in_dir(spec, &style_dir(), thread_id)
}

/// Như `with_flat_for_group` nhưng đọc/ghi trong `dir` cho trước — để
/// test không phải đổi biến môi trường `JT_STYLE_DIR` chung của cả
/// tiến trình test (như `run_style_in_dir`).
pub fn with_flat_for_group_in_dir(mut spec: Value, dir: &Path, thread_id: &str) -> Value {
    let style = read_group_style(dir, thread_id);
    if style.nexus_pack {
        spec["cardPack"] = json!("nexus");
        spec["nexusStyle"] = json!(canvas::menu_style::clamp_nexus_style(style.nexus_style));
        spec["flat"] = json!(true);
    } else if style.menu_style == canvas::menu_style::MENU_STYLE_FLAT {
        spec["flat"] = json!(true);
    }
    spec
}

/// Text dự phòng khi vẽ thẻ picker lỗi — liệt kê 7 mẫu + 2 mẫu tb.
pub fn fallback_text(style: GroupStyle, notice: &str) -> String {
    let mut lines: Vec<String> = vec!["🎨 JOHNTRAN · CHỌN STYLE".to_string()];
    if !notice.is_empty() {
        lines.push(notice.to_string());
    }
    lines.push(String::new());
    lines.push("MENU — 7 MẪU:".to_string());
    for id in 1u8..=7 {
        let (name, _) = menu_style_meta(id).unwrap_or(("?", "?"));
        lines.push(format!(
            "{}{}. {} — /style menu {}",
            if id == style.menu_style { "✓ " } else { "  " },
            id,
            name,
            id
        ));
    }
    lines.push(String::new());
    lines.push(format!(
        "BỘ CARD: {}",
        if style.nexus_pack { "NEXUS" } else { "CLASSIC (mặc định)" }
    ));
    for id in 1u8..=8 {
        let (name, _) = canvas::menu_style::nexus_style_meta(id).unwrap_or(("?", "?"));
        lines.push(format!(
            "{}{}. {} — /style nexus {}",
            if style.nexus_pack && id == style.nexus_style { "✓ " } else { "  " },
            id,
            name,
            id
        ));
    }
    lines.push("Đổi bộ: /style pack classic|nexus".to_string());
    lines.push(String::new());
    lines.push("THÔNG BÁO — 2 MẪU:".to_string());
    for id in 1u8..=2 {
        let (name, _) = tb_style_meta(id).unwrap_or(("?", "?"));
        lines.push(format!(
            "{}{}. {} — /style tb {}",
            if id == style.tb_style { "✓ " } else { "  " },
            id,
            name,
            id
        ));
    }
    lines.push(String::new());
    lines.push(STYLE_USAGE.to_string());
    lines.join("\n")
}

// ── Lệnh /style ───────────────────────────────────────────────────────────

/// Xóa file PNG thẻ picker sau 60s (như JS `cleanupLater` của /theme).
fn cleanup_later(path: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let _ = std::fs::remove_file(&path);
    });
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Render thẻ picker ra file tạm JPEG (trên blocking pool — render đồng bộ).
/// perf3: JPEG thay PNG Best — tổng encode+upload thắng ở cả 2 mức upload
/// đã đo (xem `render_style_picker_jpeg`).
async fn render_picker_temp(
    thread_id: &str,
    spec: Value,
) -> Result<PathBuf, String> {
    let thread_id = thread_id.to_string();
    let jpg = tokio::task::spawn_blocking(move || render_style_picker_jpeg(&spec))
        .await
        .map_err(|e| format!("render task lỗi: {e}"))??;
    let path = std::env::temp_dir().join(format!("jt-style-picker-{}-{}.jpg", thread_id, now_millis()));
    std::fs::write(&path, jpg).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Điểm vào duy nhất của /style.
/// - Chỉ QTV Bot và Admin (owner/admin theo `requester_role`) được dùng;
///   người thường → câu báo không có quyền theo mẫu tb của nhóm.
///   (Router KHÔNG chặn trước như /theme — chặn trước sẽ trả
///   `ROLE_DENIED` trơn, mất format tb của nhóm.)
/// - Không args / `help|list|show` → thẻ picker.
/// - `menu <1-7|random|next|reset>` / `tb <1|2>` → lưu theo nhóm rồi gửi
///   lại thẻ picker kèm notice xác nhận.
/// - Args sai → 1 dòng hướng dẫn ngắn (không hiện thẻ).
pub async fn run_style(ctx: &CmdCtx<'_>) -> CmdReply {
    run_style_in_dir(ctx, &style_dir()).await
}

/// Như `run_style` nhưng đọc/ghi trong `dir` cho trước — để test không
/// phải đổi biến môi trường `JT_STYLE_DIR` chung của cả tiến trình test
/// (2 test chạy song song sẽ đua nhau đổi/xóa biến đó và đọc nhầm thư
/// mục của nhau).
pub async fn run_style_in_dir(ctx: &CmdCtx<'_>, dir: &Path) -> CmdReply {
    let style = read_group_style(dir, ctx.thread_id);

    let role = crate::syscmds::requester_role(ctx.uid_from, ctx.config);
    if !matches!(role, "owner" | "admin") {
        // tb 1 "Thẻ RTF Hiện Đại": câu chặn gửi dạng thẻ Canvas, tự thu
        // hồi sau 8s (user chốt 2026-11-27 ~21:47) qua
        // `CmdReply::AttachmentRecall` — listen.rs hẹn `undo_message`
        // sau khi gửi xong (dùng id tin đã gửi). Render lỗi thì fallback
        // về text khung như trước. tb 2 giữ 1 dòng text như trước.
        if style.tb_style == 1 {
            let spec = serde_json::json!({
                "type": "tb",
                "tbStyle": 1,
                "text": "🚫 Bạn không có quyền sử dụng lệnh này.",
                "title": "THÔNG BÁO",
                "requesterName": ctx.sender_display_name(),
            });
            if let Ok(path) =
                crate::syscmds::render_png_temp("tb", ctx.thread_id, spec).await
            {
                cleanup_later(path.clone());
                return CmdReply::AttachmentRecall {
                    text: String::new(),
                    file: path,
                    recall_secs: 8,
                };
            }
        }
        return CmdReply::Text(format_denied(style.tb_style));
    }

    let args: Vec<String> = ctx.args.iter().map(|a| a.trim().to_string()).collect();
    let first = args.first().map(|a| a.to_lowercase());

    let (style, notice) = match first.as_deref() {
        None | Some("help") | Some("list") | Some("show") => (style, String::new()),
        Some("pack") => {
            let Some(input) = args.get(1).map(|s| s.to_lowercase()) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let nexus_pack = match input.as_str() {
                "nexus" | "new" | "n" => true,
                "classic" | "legacy" | "old" | "cu" | "cũ" => false,
                _ => return CmdReply::Text(STYLE_USAGE.to_string()),
            };
            let next = GroupStyle { nexus_pack, ..style };
            if let Err(e) = write_group_style(&dir, ctx.thread_id, next) {
                return CmdReply::Text(format!("❌ {e}"));
            }
            (
                next,
                format!(
                    "✅ Đã chuyển sang bộ card {} cho nhóm này. Card cũ vẫn được giữ nguyên.",
                    if nexus_pack { "JOHNTRAN NEXUS" } else { "CLASSIC" }
                ),
            )
        }
        Some("nexus") => {
            let Some(input) = args.get(1) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let Some(picked) = normalize_nexus_selection(input, style.nexus_style) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let next = GroupStyle {
                nexus_pack: true,
                nexus_style: picked,
                ..style
            };
            if let Err(e) = write_group_style(&dir, ctx.thread_id, next) {
                return CmdReply::Text(format!("❌ {e}"));
            }
            let (name, _) = canvas::menu_style::nexus_style_meta(picked).unwrap_or(("?", "?"));
            (
                next,
                format!("✅ Đã chọn NEXUS style {picked} · {name} cho nhóm này."),
            )
        }
        Some("menu") if args.get(1).is_some_and(|v| v.eq_ignore_ascii_case("nexus")) => {
            let next = GroupStyle {
                nexus_pack: true,
                ..style
            };
            if let Err(e) = write_group_style(&dir, ctx.thread_id, next) {
                return CmdReply::Text(format!("❌ {e}"));
            }
            (
                next,
                format!(
                    "✅ Đã bật JOHNTRAN NEXUS cho toàn bộ card của nhóm này · Style {}.",
                    next.nexus_style
                ),
            )
        }
        Some("menu") => {
            let Some(input) = args.get(1) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let Some(picked) = normalize_menu_selection(input, style.menu_style) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let next = GroupStyle {
                menu_style: picked,
                nexus_pack: false,
                ..style
            };
            if let Err(e) = write_group_style(&dir, ctx.thread_id, next) {
                return CmdReply::Text(format!("❌ {e}"));
            }
            let (name, _) = menu_style_meta(picked).unwrap_or(("?", "?"));
            (
                next,
                format!("✅ Đã chọn mẫu menu {picked} · {name} cho nhóm này."),
            )
        }
        Some("tb") => {
            let Some(input) = args.get(1) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let Some(picked) = normalize_tb_selection(input) else {
                return CmdReply::Text(STYLE_USAGE.to_string());
            };
            let next = GroupStyle {
                tb_style: picked,
                ..style
            };
            if let Err(e) = write_group_style(&dir, ctx.thread_id, next) {
                return CmdReply::Text(format!("❌ {e}"));
            }
            let (name, _) = tb_style_meta(picked).unwrap_or(("?", "?"));
            (
                next,
                format!("✅ Đã chọn mẫu thông báo {picked} · {name} cho nhóm này."),
            )
        }
        Some(_) => return CmdReply::Text(STYLE_USAGE.to_string()),
    };

    let spec = style_picker_spec(style, &notice);
    match render_picker_temp(ctx.thread_id, spec).await {
        Ok(path) => {
            cleanup_later(path.clone());
            CmdReply::Attachment {
                text: notice,
                file: path,
            }
        }
        Err(e) => CmdReply::Text(format!("{}\n({})", fallback_text(style, &notice), e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_style_dir() -> PathBuf {
        let n = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("jt-style-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tạo thư mục test");
        dir
    }

    fn ctx_for_test(args: Vec<String>) -> CmdCtx<'static> {
        let config = Box::leak(Box::new(config::Config::default()));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-style-test-store.json"),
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

    fn admin_ctx_for_test(args: Vec<String>) -> CmdCtx<'static> {
        // Config mặc định có admin_bot rỗng → dựng config với uid "100"
        // là admin đầu tiên (= owner theo requester_role).
        let mut config = config::Config::default();
        config.admin_bot = vec!["100".to_string()];
        let config = Box::leak(Box::new(config));
        let thread_store = Box::leak(Box::new(store::ThreadStore {
            store: store::Store::new_json("/tmp/jt-style-test-store2.json"),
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

    // ── normalize_menu_selection ──

    #[test]
    fn menu_chon_so_1_den_7() {
        for n in 1u8..=7 {
            assert_eq!(
                normalize_menu_selection(&n.to_string(), 1),
                Some(n),
                "số {n} phải giữ nguyên"
            );
        }
        assert_eq!(normalize_menu_selection(" 3 ", 1), Some(3));
    }

    #[test]
    fn menu_next_quay_vong_va_tu_dong_nghia() {
        assert_eq!(normalize_menu_selection("next", 1), Some(2));
        assert_eq!(normalize_menu_selection("next", 6), Some(7));
        assert_eq!(normalize_menu_selection("next", 7), Some(1));
        for w in ["tiep", "tiếp", "ke-tiep", "kế-tiếp", "NEXT"] {
            assert_eq!(normalize_menu_selection(w, 2), Some(3), "từ {w} phải ra next");
        }
    }

    #[test]
    fn menu_reset_ve_1_va_random_trong_khoang() {
        for w in ["reset", "default", "RESET"] {
            assert_eq!(normalize_menu_selection(w, 5), Some(1), "từ {w} phải về 1");
        }
        for w in ["random", "rand", "ngau-nhien", "ngẫu nhiên", "RANDOM"] {
            let got = normalize_menu_selection(w, 1).expect("random phải ra số");
            assert!((1..=7).contains(&got), "random ra ngoài 1-7: {got}");
        }
    }

    #[test]
    fn menu_sai_tra_none() {
        for w in ["", "0", "8", "9", "xyz", "mau-do", "2.5"] {
            assert_eq!(normalize_menu_selection(w, 1), None, "từ {w:?} phải sai");
        }
    }

    #[test]
    fn nexus_chon_du_8_style_va_random_next_reset() {
        for n in 1u8..=8 {
            assert_eq!(normalize_nexus_selection(&n.to_string(), 1), Some(n));
        }
        assert_eq!(normalize_nexus_selection("next", 8), Some(1));
        assert_eq!(normalize_nexus_selection("next", 3), Some(4));
        assert_eq!(normalize_nexus_selection("reset", 7), Some(1));
        let random = normalize_nexus_selection("random", 1).unwrap();
        assert!((1..=8).contains(&random));
        for bad in ["", "0", "9", "wrong"] {
            assert_eq!(normalize_nexus_selection(bad, 1), None);
        }
    }

    // ── normalize_tb_selection ──

    #[test]
    fn tb_chi_nhan_1_2() {
        assert_eq!(normalize_tb_selection("1"), Some(1));
        assert_eq!(normalize_tb_selection("2"), Some(2));
        for w in ["", "0", "3", "random", "next", "reset", " 1 "] {
            // " 1 " có khoảng trắng: trim trong normalize_tb_selection
            // chỉ trim đầu/cuối của cả input — " 1 " trim ra "1" nên
            // NHẬN; các từ còn lại phải sai.
            if w.trim() == "1" {
                assert_eq!(normalize_tb_selection(w), Some(1));
            } else {
                assert_eq!(normalize_tb_selection(w), None, "từ {w:?} phải sai");
            }
        }
    }

    // ── đọc/ghi theo nhóm ──

    #[test]
    fn doc_ghi_style_theo_nhom() {
        let dir = fresh_style_dir();
        // Chưa có file → mặc định menu 1, tb 2.
        assert_eq!(read_group_style(&dir, "111"), GroupStyle::default());
        // Ghi nhóm 111 → chỉ nhóm 111 đổi, nhóm 222 vẫn mặc định.
        let s = GroupStyle {
            menu_style: 4,
            tb_style: 1,
            ..GroupStyle::default()
        };
        write_group_style(&dir, "111", s).expect("ghi style nhóm 111");
        assert_eq!(read_group_style(&dir, "111"), s);
        assert_eq!(read_group_style(&dir, "222"), GroupStyle::default());
        std::fs::write(dir.join("legacy.json"), r#"{"menuStyle": 5, "tbStyle": 1}"#).unwrap();
        let legacy = read_group_style(&dir, "legacy");
        assert_eq!(legacy.menu_style, 5);
        assert_eq!(legacy.tb_style, 1);
        assert!(!legacy.nexus_pack);
        assert_eq!(legacy.nexus_style, DEFAULT_NEXUS_STYLE);
        // File đúng schema.
        let raw = std::fs::read_to_string(dir.join("111.json")).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["menuStyle"], 4);
        assert_eq!(v["tbStyle"], 1);
        assert_eq!(v["cardPack"], "classic");
        assert_eq!(v["nexusStyle"], 1);
        assert!(v["updatedAt"].as_str().unwrap().ends_with('Z'));
        // File JSON hỏng → mặc định, không panic.
        std::fs::write(dir.join("111.json"), "{hong").unwrap();
        assert_eq!(read_group_style(&dir, "111"), GroupStyle::default());
        // Số ngoài khoảng → clamp về mặc định từng field.
        std::fs::write(dir.join("111.json"), r#"{"menuStyle": 99, "tbStyle": 7}"#).unwrap();
        assert_eq!(read_group_style(&dir, "111"), GroupStyle::default());
        // Thread id lạ không thoát khỏi thư mục (không tạo file ngoài).
        write_group_style(&dir, "../../etc/passwd", s).expect("ghi id lạ");
        assert!(dir.join("etcpasswd.json").exists());
        assert!(!Path::new("/tmp/etc").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── format tb ──

    #[test]
    fn format_alert_tb2_mot_dong_tb1_co_khung() {
        let text = "🚫 Bạn không có quyền sử dụng lệnh này.";
        assert_eq!(format_alert(2, text), text);
        assert_eq!(format_denied(2), text);
        let card = format_alert(1, text);
        assert!(card.contains('┌') && card.contains('└'));
        assert!(card.contains(text));
        assert_eq!(card.lines().count(), 3);
        // Số ngoài khoảng → về mặc định tb 2.
        assert_eq!(format_alert(9, text), text);
    }

    // ── spec + fallback ──

    #[test]
    fn picker_spec_dung_shape() {
        let spec = style_picker_spec(
            GroupStyle {
                menu_style: 3,
                tb_style: 1,
            ..GroupStyle::default()
        },
            "✅ Đã chọn mẫu menu 3.",
        );
        assert_eq!(spec["type"], "style-picker");
        assert_eq!(spec["menuStyle"], 3);
        assert_eq!(spec["tbStyle"], 1);
        assert_eq!(spec["cardPack"], "classic");
        assert_eq!(spec["nexusStyle"], 1);
        assert_eq!(spec["notice"], "✅ Đã chọn mẫu menu 3.");
    }

    #[test]
    fn fallback_text_co_du_mau_va_dau_chon() {
        let text = fallback_text(
            GroupStyle {
                menu_style: 6,
                tb_style: 2,
            ..GroupStyle::default()
        },
            "",
        );
        assert!(text.contains("✓ 6. Starry Night Cyber Glass"));
        assert!(text.contains("7. Aurora Flat"));
        assert!(text.contains("✓ 2. Minimalist Capsule"));
        assert!(text.contains("MENU — 7 MẪU:"));
        assert!(text.contains("THÔNG BÁO — 2 MẪU:"));
    }

    // ── with_flat_for_group ──

    #[test]
    fn with_flat_chi_nhan_khi_nhom_chon_7() {
        let dir = fresh_style_dir();
        // Nhóm chưa chọn gì (mặc định 1) → spec giữ nguyên, không có "flat".
        let spec = with_flat_for_group_in_dir(json!({"type": "mybank"}), &dir, "111");
        assert!(spec.get("flat").is_none());
        // Nhóm chọn 3 → vẫn không có "flat" (style 1..=6 không đổi).
        write_group_style(
            &dir,
            "111",
            GroupStyle {
                menu_style: 3,
                tb_style: 2,
            ..GroupStyle::default()
        },
        )
        .unwrap();
        let spec = with_flat_for_group_in_dir(json!({"type": "mybank"}), &dir, "111");
        assert!(spec.get("flat").is_none());
        // Nhóm chọn 7 → nhét "flat": true; nhóm khác vẫn không.
        write_group_style(
            &dir,
            "111",
            GroupStyle {
                menu_style: 7,
                tb_style: 2,
            ..GroupStyle::default()
        },
        )
        .unwrap();
        let spec = with_flat_for_group_in_dir(json!({"type": "mybank"}), &dir, "111");
        assert_eq!(spec["flat"], true);
        let spec = with_flat_for_group_in_dir(json!({"type": "mybank"}), &dir, "222");
        assert!(spec.get("flat").is_none());

        let mut nexus = read_group_style(&dir, "111");
        nexus.nexus_pack = true;
        nexus.nexus_style = 6;
        write_group_style(&dir, "111", nexus).unwrap();
        let spec = with_flat_for_group_in_dir(json!({"type": "mybank"}), &dir, "111");
        assert_eq!(spec["flat"], true);
        assert_eq!(spec["cardPack"], "nexus");
        assert_eq!(spec["nexusStyle"], 6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── run_style ──

    #[tokio::test]
    async fn run_style_nguoi_thuong_bi_chan_theo_tb_nhom() {
        let dir = fresh_style_dir();
        // Nhóm đang chọn tb 1 → câu chặn gửi dạng thẻ tb 1, tự thu hồi 8s.
        write_group_style(
            &dir,
            "123",
            GroupStyle {
                menu_style: 1,
                tb_style: 1,
            ..GroupStyle::default()
        },
        )
        .unwrap();
        // ctx uid "100", config mặc định (admin_bot rỗng) → role user.
        let ctx = ctx_for_test(vec![]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::AttachmentRecall {
                file,
                recall_secs,
                ..
            } => {
                assert_eq!(recall_secs, 8, "tb 1 tự hủy sau 8s");
                assert!(file.exists(), "thẻ tb 1 phải được ghi ra file");
                assert_eq!(file.extension().and_then(|e| e.to_str()), Some("jpg"));
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("người thường, nhóm tb 1 phải bị chặn bằng thẻ AttachmentRecall"),
        }
        // Nhóm đang chọn tb 2 → câu chặn giữ 1 dòng text.
        write_group_style(
            &dir,
            "123",
            GroupStyle {
                menu_style: 1,
                tb_style: 2,
            ..GroupStyle::default()
        },
        )
        .unwrap();
        let ctx = ctx_for_test(vec![]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::Text(t) => {
                assert!(t.contains("không có quyền"));
                assert!(!t.contains('┌'), "tb 2 phải ra 1 dòng, không thẻ khung");
            }
            _ => panic!("người thường, nhóm tb 2 phải bị chặn bằng Text"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_style_admin_xem_picker_va_doi_menu() {
        let dir = fresh_style_dir();
        // Không args → thẻ picker, notice rỗng.
        let ctx = admin_ctx_for_test(vec![]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        let file = match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(text, "");
                assert!(file.exists(), "JPEG picker phải được ghi ra file");
                assert_eq!(file.extension().and_then(|e| e.to_str()), Some("jpg"));
                // perf3: picker gửi JPEG q88 thay PNG Best — file phải
                // là JPEG thật (magic FF D8), không chỉ đổi đuôi.
                let bytes = std::fs::read(&file).expect("đọc file picker");
                assert!(bytes.len() > 1000 && bytes[0] == 0xFF && bytes[1] == 0xD8);
                file
            }
            _ => panic!("admin xem picker phải trả Attachment"),
        };
        let _ = std::fs::remove_file(&file);

        // /style menu 4 → notice đúng + lưu theo nhóm.
        let ctx = admin_ctx_for_test(vec!["menu".to_string(), "4".to_string()]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(
                    text,
                    "✅ Đã chọn mẫu menu 4 · Frosted Glass Welcome cho nhóm này."
                );
                assert!(file.exists());
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("/style menu 4 phải trả Attachment"),
        }
        assert_eq!(
            read_group_style(&dir, "123"),
            GroupStyle {
                menu_style: 4,
                tb_style: 2,
                ..GroupStyle::default()
        }
        );

        // /style tb 1 → notice đúng + lưu.
        let ctx = admin_ctx_for_test(vec!["tb".to_string(), "1".to_string()]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::Attachment { text, file } => {
                assert_eq!(
                    text,
                    "✅ Đã chọn mẫu thông báo 1 · Thẻ RTF Hiện Đại cho nhóm này."
                );
                let _ = std::fs::remove_file(&file);
            }
            _ => panic!("/style tb 1 phải trả Attachment"),
        }
        assert_eq!(read_group_style(&dir, "123").tb_style, 1);

        // /style menu sai → 1 dòng hướng dẫn, không đổi file.
        let ctx = admin_ctx_for_test(vec!["menu".to_string(), "9".to_string()]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::Text(t) => assert_eq!(t, STYLE_USAGE),
            _ => panic!("args sai phải trả Text hướng dẫn"),
        }
        assert_eq!(read_group_style(&dir, "123").menu_style, 4);

        // /style xyz → 1 dòng hướng dẫn.
        let ctx = admin_ctx_for_test(vec!["xyz".to_string()]);
        let reply = run_style_in_dir(&ctx, &dir).await;
        match reply {
            CmdReply::Text(t) => assert_eq!(t, STYLE_USAGE),
            _ => panic!("lệnh con sai phải trả Text hướng dẫn"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
