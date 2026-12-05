//! /checkapi — kiểm tra sức khỏe các API ngoài mà bot dùng.
//!
//! | Quy tắc | Cách làm |
//! |---|
//! | `/checkapi` trần = tất cả check; `/checkapi ai\|media\|zalo` lọc 1 nhóm | [`parse_filter`] |
//! | Mỗi check timeout 5s, chạy song song (JoinSet) — wall ~5s, dưới COMMAND_TIMEOUT 25s | [`checkapi_run`] |
//! | OpenAI/Gemini chỉ gọi list-models (GET /v1/models, GET /v1beta/models), không đốt token | probe `GetBearer` / `GetApiKeyHeader` |
//! | Không log key — detail chỉ chuỗi cố định (200 OK, HTTP 401, TIMEOUT 5s, NO KEY) | [`classify_http_status`], không bao giờ đưa URL/key vào detail |
//! | Thiếu key → CHƯA CẤU HÌNH, không tính FAIL | [`CheckStatus::NoKey`] |
//! | SoundCloud dùng đúng `music::soundcloud::search` (discovery + cache client_id sẵn có) | probe `SoundCloud` |
//! | Provider thêm chỉ hiện khi đủ NAME+KEY+MODEL | [`build_checks`] |
//! | Từ điển local (nhóm B) — probe local, không HTTP | probe `LocalDict` |
//! | TTS local (nhóm C) — chỉ kiểm tra lệnh `say` (macOS sẵn có) trong PATH, không phát tiếng, không cài thêm | probe `LocalTts` |
//! | Paste riêng (nhóm D) — GET `{paste_base_url}/paste` (kho paste RAM-only trên server panel) | probe `Get` |
//! | JT-API riêng — GET `{base}/health`, base từ config `services.jt_api_base_url` (trống = chưa cấu hình) | probe `Get` |
//! | Google TTS / dict.minhqnd.com đã bỏ — thay bằng TTS local / Từ điển local; khôi phục nếu nhóm B/C không làm được | — |
//!
//! Nhóm Khác (LRCLIB, Từ điển local, TTS local, Paste local, JT-API
//! riêng) chỉ hiện khi check tất cả — lọc `ai|media|zalo` không bao
//! gồm chúng (user chốt: các check này là phụ, không thuộc 3 nhóm chính).
//!
//! Endpoint đã xác minh trong code (không bịa URL):
//! - OpenAI: `{openai_base_url}/models` (Bearer) — như /ask.
//! - Gemini: `{ASK_DEFAULT_GEMINI_BASE_URL}/models` (header
//!   `x-goog-api-key`) — như /ask.
//! - KLIPY: `api.klipy.com/api/v1/{key}/gifs/search` — như /gif
//!   (`media.klipy.com` chỉ là CDN file GIF, không check).
//! - SoundCloud: `music::soundcloud::search` — như /scl.
//! - TikTok: trang video `www.tiktok.com/@user/video/<id>` — gọi
//!   thẳng nền tảng (như /tiktok, không qua API trung gian).
//! - DuckDuckGo: `duckduckgo.com/?q=…&iax=images&ia=images` — như /gif.
//! - Pinterest: `www.pinterest.com/search/pins/?q=…` — như /pin.
//! - Mixkit: 1 URL `assets.mixkit.co/videos/…` trong `assets/vdgirl.json`
//!   — như /vdgirl (chỉ đọc status, không tải video).
//! - Paste riêng: `GET {base}/paste` — kho paste RAM-only trên chính
//!   server panel của bot (như /adc: POST `{base}/paste` rồi đọc lại
//!   `GET {base}/paste/{id}`).
//! - Facebook: `www.facebook.com/plugins/oembed?url=…` — như /infofb
//!   (bot không dùng graph.facebook.com; 400 → WARN vì oEmbed cần
//!   token; noembed fallback đã bỏ nên lỗi thì /infofb báo lỗi).
//! - Discord-decor: `raw.githubusercontent.com/DEVTRAN07/Discord-decor/…`
//!   — như /stk (khung 1–170 đã mirror về repo của user; probe file
//!   khung tĩnh 65 — khung Premium 201–220 CHƯA mirror nên không probe).
//!   KHÔNG check CDN Discord nữa.
//! - elwey.fr: `elwey.fr/decorations/` — như /get.
//! - Imgur: `i.imgur.com/…` — GIF autosend (`assets/autosend.json`).
//! - YouTube: `www.youtube.com/oembed?url=…&format=json` — như /getlink.
//! - TikTok: `www.tiktok.com` — trang chủ (đường /tiktok gọi thẳng
//!   trang video, không qua API trung gian).
//! - Zalo Core: `ZaloBot::keep_alive` — phiên đăng nhập còn hiệu lực.
//! - Zalo Sticker CDN: `stickers.zaloapp.com/sticker` — như /spamsticker.
//! - LRCLIB: `lrclib.net/api/search?track_name=…` — như /lyric.
//! - Từ điển local: tra từ mẫu "trí tuệ" bằng lookup thật
//!   `games::local_dict::lookup` (TSV `assets/vi_dict.tsv`) — như
//!   /ghepchu (không HTTP).
//! - TTS local: lệnh `say` trong PATH (macOS sẵn có, không cài thêm)
//!   — như /noi; không có `say` → CHƯA CẤU HÌNH (không báo SỐNG sai).
//! - Paste riêng: `GET {paste_base_url}/paste` — trả JSON
//!   `{"status":"ok","service":"paste","count":N}` (route thật của
//!   nhóm D trên server panel).
//! - JT-API (riêng): `GET {base}/health` — service mới `apps/jt-api`
//!   (cổng mặc định 8001); base từ config `services.jt_api_base_url`
//!   (xem [`jt_api_base`]); trống = CHƯA CẤU HÌNH, không tính FAIL.
//! - KHÔNG check Ollama: nhóm A bỏ Ollama (user chốt 2026-12-05 11:32,
//!   không cài thêm gì trên máy).
//! - KHÔNG check Google TTS / dict.minhqnd.com nữa: đã thay bằng TTS
//!   local / Từ điển local (khôi phục nếu nhóm B/C không làm được).
//! - KHÔNG check ESPN/Wikipedia: registry không có /dich, /bongda,
//!   /wiki. KHÔNG check VietQR mạng: /mybank giải mã QR local.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::task::JoinSet;

/// Cú pháp /checkapi (hiện trong tin hướng dẫn).
pub const CHECKAPI_USAGE: &str =
    "Dùng: /checkapi — kiểm tra tất cả API\n/checkapi ai | media | zalo — chỉ kiểm tra 1 nhóm";
/// Role /checkapi: 0 — mọi người trong nhóm đã bật bot đều dùng được.
pub const CHECKAPI_ROLE: u8 = 0;
/// Cooldown /checkapi: 5s (gọi API ngoài, không cho spam) — router dùng
/// const này trong `command_cooldown_secs`.
pub const CHECKAPI_COOLDOWN_SECS: u64 = 5;
/// Timeout mỗi check: 5s — wall ~5s khi chạy song song.
pub const CHECKAPI_TIMEOUT: Duration = Duration::from_secs(5);
/// Từ mẫu tra trong từ điển local — phải có trong từ điển local
/// (xem [`local_dict_lookup`]).
pub const LOCAL_DICT_SAMPLE_WORD: &str = "trí tuệ";

/// Nhóm check — thứ tự hiển thị cố định trên thẻ + caption.
pub const GROUP_AI: &str = "AI";
pub const GROUP_MEDIA: &str = "Media";
pub const GROUP_ZALO: &str = "Zalo";
pub const GROUP_OTHER: &str = "Khác";

/// Trạng thái 1 check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    /// API trả 2xx (hoặc tìm được kết quả).
    Ok,
    /// API tới được nhưng bị chặn/cần quyền (401/403/429) — không tính lỗi hẳn.
    Warn,
    /// API lỗi / timeout / không tới được.
    Fail,
    /// Chưa cấu hình key — không tính FAIL.
    NoKey,
}

impl CheckStatus {
    /// Nhãn badge trên thẻ Canvas.
    pub fn badge(self) -> &'static str {
        match self {
            CheckStatus::Ok => "OK",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
            CheckStatus::NoKey => "CHƯA CẤU HÌNH",
        }
    }

    /// Dấu + nhãn trong caption card.
    pub fn mark(self) -> &'static str {
        match self {
            CheckStatus::Ok => "✓ OK",
            CheckStatus::Warn => "⚠ WARN",
            CheckStatus::Fail => "✗ FAIL",
            CheckStatus::NoKey => "○ CHƯA CẤU HÌNH",
        }
    }

    /// Chuỗi trạng thái trong spec JSON (renderer đọc).
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::NoKey => "nokey",
        }
    }
}

/// Kết quả 1 API đã check.
#[derive(Debug, Clone)]
pub struct ApiCheck {
    /// Nhóm: "AI" | "Media" | "Zalo" | "Khác".
    pub group: &'static str,
    /// Tên hiển thị (vd "OpenAI").
    pub name: String,
    /// Lệnh dùng API này (vd "/ask") — ghi chú trên thẻ.
    pub used_by: &'static str,
    pub status: CheckStatus,
    /// Thời gian check (ms).
    pub ms: u64,
    /// Chi tiết — CHỈ chuỗi cố định (vd "200 OK", "HTTP 401",
    /// "TIMEOUT 5s", "NO KEY"), không bao giờ chứa URL/key.
    pub detail: String,
}

impl ApiCheck {
    fn new(
        group: &'static str,
        name: impl Into<String>,
        used_by: &'static str,
        status: CheckStatus,
        ms: u64,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            group,
            name: name.into(),
            used_by,
            status,
            ms,
            detail: detail.into(),
        }
    }
}

/// Tổng hợp từ danh sách check — thẻ + caption dùng chung.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckSummary {
    pub ok: usize,
    pub warn: usize,
    pub fail: usize,
    pub nokey: usize,
    pub total: usize,
    /// Thời gian trung bình mỗi check (ms).
    pub avg_ms: u64,
}

/// Đếm badge + thời gian trung bình (0 khi rỗng).
pub fn summarize(checks: &[ApiCheck]) -> CheckSummary {
    let mut s = CheckSummary {
        total: checks.len(),
        ..Default::default()
    };
    let mut sum_ms: u64 = 0;
    for c in checks {
        match c.status {
            CheckStatus::Ok => s.ok += 1,
            CheckStatus::Warn => s.warn += 1,
            CheckStatus::Fail => s.fail += 1,
            CheckStatus::NoKey => s.nokey += 1,
        }
        sum_ms += c.ms;
    }
    s.avg_ms = if s.total > 0 {
        sum_ms / s.total as u64
    } else {
        0
    };
    s
}

/// Nhóm lọc của /checkapi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckFilter {
    All,
    Ai,
    Media,
    Zalo,
}

impl CheckFilter {
    /// Nhãn trong spec JSON + caption.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckFilter::All => "all",
            CheckFilter::Ai => "ai",
            CheckFilter::Media => "media",
            CheckFilter::Zalo => "zalo",
        }
    }

    /// Nhóm này có được check không (Khác chỉ khi check tất cả).
    fn includes(self, group: &str) -> bool {
        match self {
            CheckFilter::All => true,
            CheckFilter::Ai => group == GROUP_AI,
            CheckFilter::Media => group == GROUP_MEDIA,
            CheckFilter::Zalo => group == GROUP_ZALO,
        }
    }
}

/// Parse arg lọc: trần → tất cả; `ai|media|zalo` → 1 nhóm
/// (không phân biệt hoa/thường); còn lại → None (báo usage).
pub fn parse_filter(args: &[String]) -> Option<CheckFilter> {
    match args.first().map(|a| a.trim().to_lowercase()) {
        None => Some(CheckFilter::All),
        Some(a) if a.is_empty() => Some(CheckFilter::All),
        Some(a) if a == "ai" => Some(CheckFilter::Ai),
        Some(a) if a == "media" => Some(CheckFilter::Media),
        Some(a) if a == "zalo" => Some(CheckFilter::Zalo),
        Some(_) => None,
    }
}

/// Kết quả /checkapi: text ngắn (usage) hoặc thẻ Canvas + caption đầy đủ
/// (card gửi 1 tin duy nhất: ảnh + caption đầy đủ, xem listen.rs).
#[derive(Debug, Clone)]
pub enum CheckApiOutcome {
    Text(String),
    Card { spec: Value, caption: String },
}

/// Phân loại HTTP status thành (trạng thái, detail cố định).
/// - 2xx → OK ("200 OK" khi đúng 200).
/// - 401/403/429 → WARN (tới được, bị chặn/cần quyền).
/// - 400 → WARN chỉ khi `warn_400` (vd Facebook oEmbed cần token);
///   còn lại FAIL.
/// - 4xx/5xx khác → FAIL.
pub fn classify_http_status(code: u16, warn_400: bool) -> (CheckStatus, String) {
    if (200..300).contains(&code) {
        if code == 200 {
            (CheckStatus::Ok, "200 OK".to_string())
        } else {
            (CheckStatus::Ok, format!("HTTP {code}"))
        }
    } else if code == 401 || code == 403 || code == 429 {
        (CheckStatus::Warn, format!("HTTP {code}"))
    } else if code == 400 && warn_400 {
        (CheckStatus::Warn, "HTTP 400".to_string())
    } else {
        (CheckStatus::Fail, format!("HTTP {code}"))
    }
}

/// Quét mã HTTP trong chuỗi lỗi (vd MusicError "Network error: HTTP
/// 401") — chỉ lấy số, không đưa chuỗi lỗi (có thể chứa URL) ra ngoài.
fn http_code_in_error(err: &str) -> Option<u16> {
    let bytes = err.as_bytes();
    let mut i = 0;
    while i + 8 <= bytes.len() {
        if &err[i..i + 5] == "HTTP " {
            let code: String = err[i + 5..].chars().take(3).collect();
            if code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = code.parse::<u16>() {
                    return Some(n);
                }
            }
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Probe
// ---------------------------------------------------------------------------

/// Cách gọi 1 API (không chứa key trong detail/log).
#[derive(Debug)]
enum ProbeKind {
    /// GET thường (chỉ đọc status, không đọc body).
    Get { url: String, warn_400: bool },
    /// GET + `Authorization: Bearer <key>` (list-models OpenAI-compat).
    GetBearer { url: String, key: String },
    /// GET + header key riêng (Gemini `x-goog-api-key`).
    GetApiKeyHeader {
        url: String,
        header: &'static str,
        key: String,
    },
    /// Tìm SoundCloud qua `music::soundcloud::search` (như /scl).
    SoundCloud,
    /// Tra 1 từ mẫu trong từ điển local (nhóm B) — không HTTP.
    LocalDict,
    /// Kiểm tra lệnh `say` (macOS sẵn có) trong PATH (nhóm C) —
    /// không phát tiếng thật, không cài thêm.
    LocalTts,
}

/// 1 check cần chạy: mô tả tĩnh + cách probe (None = thiếu key → NoKey).
struct CheckDef {
    group: &'static str,
    name: String,
    used_by: &'static str,
    probe: Option<ProbeKind>,
}

impl CheckDef {
    fn no_key(group: &'static str, name: impl Into<String>, used_by: &'static str) -> Self {
        Self {
            group,
            name: name.into(),
            used_by,
            probe: None,
        }
    }

    fn get(
        group: &'static str,
        name: impl Into<String>,
        used_by: &'static str,
        url: impl Into<String>,
    ) -> Self {
        Self {
            group,
            name: name.into(),
            used_by,
            probe: Some(ProbeKind::Get {
                url: url.into(),
                warn_400: false,
            }),
        }
    }
}

fn trim_base(base: &str) -> String {
    base.trim().trim_end_matches('/').to_string()
}

/// Tra từ mẫu trong từ điển local (nhóm B) — lookup thật
/// `games::local_dict::lookup` (TSV → curated → kho dự phòng),
/// không HTTP.
fn local_dict_lookup(word: &str) -> bool {
    games::local_dict::lookup(word)
        .map(|entry| !entry.definition.trim().is_empty())
        .unwrap_or(false)
}

/// Tìm lệnh `say` (macOS sẵn có, không cài thêm) trong 1 chuỗi PATH cho
/// trước — tách riêng để test được mà không đụng PATH thật.
/// Chỉ `say` được tính; Piper đã bỏ (user chốt 2026-12-05 11:32).
fn find_say_in_path(path_var: &std::ffi::OsStr) -> bool {
    std::env::split_paths(path_var).any(|dir| dir.join("say").is_file())
}

/// Lệnh `say` có trong PATH không (nhóm C).
fn local_tts_available() -> bool {
    std::env::var_os("PATH")
        .map(|p| find_say_in_path(&p))
        .unwrap_or(false)
}

/// Base URL service JT-API riêng (`apps/jt-api`, cổng mặc định 8001) —
/// lấy từ config `services.jt_api_base_url` (router truyền vào, xem
/// [`checkapi_run`]); trống = chưa cấu hình. Không đọc env process
/// trực tiếp: `config::read_dotenv` không load process env.
fn jt_api_base(base_url: &str) -> Option<String> {
    let base = trim_base(base_url);
    if base.is_empty() {
        None
    } else {
        Some(base)
    }
}

/// Dựng danh sách check theo filter + key đã cấu hình.
/// Thứ tự = thứ tự hiển thị trên thẻ (AI → Media → Zalo → Khác).
/// Provider thêm chỉ vào danh sách khi đủ NAME+KEY+MODEL.
/// `paste_base_url`: base URL server panel (`game.base_url`, trống =
/// `http://localhost:8000`) để probe kho paste riêng của bot.
/// `jt_api_base_url`: base URL service JT-API riêng
/// (`services.jt_api_base_url`, trống = chưa cấu hình).
fn build_checks(
    ai: &config::AiConfig,
    filter: CheckFilter,
    paste_base_url: &str,
    jt_api_base_url: &str,
) -> Vec<CheckDef> {
    let mut out: Vec<CheckDef> = Vec::new();
    if filter.includes(GROUP_AI) {
        // OpenAI — GET {base}/models, Bearer (không đốt token).
        let base = trim_base(&ai.openai_base_url);
        let base = if base.is_empty() {
            config::ASK_DEFAULT_OPENAI_BASE_URL.to_string()
        } else {
            base
        };
        if ai.openai_api_key.trim().is_empty() {
            out.push(CheckDef::no_key(GROUP_AI, "OpenAI", "/ask"));
        } else {
            out.push(CheckDef {
                group: GROUP_AI,
                name: "OpenAI".to_string(),
                used_by: "/ask",
                probe: Some(ProbeKind::GetBearer {
                    url: format!("{base}/models"),
                    key: ai.openai_api_key.clone(),
                }),
            });
        }
        // Gemini — GET {base}/models, header x-goog-api-key.
        if ai.gemini_api_key.trim().is_empty() {
            out.push(CheckDef::no_key(GROUP_AI, "Gemini", "/ask"));
        } else {
            out.push(CheckDef {
                group: GROUP_AI,
                name: "Gemini".to_string(),
                used_by: "/ask",
                probe: Some(ProbeKind::GetApiKeyHeader {
                    url: format!("{}/models", config::ASK_DEFAULT_GEMINI_BASE_URL),
                    header: "x-goog-api-key",
                    key: ai.gemini_api_key.clone(),
                }),
            });
        }
        // KLIPY — GET /api/v1/{key}/gifs/search (key trong path theo
        // đúng API KLIPY; key không bao giờ vào detail/log).
        if ai.klipy_api_key.trim().is_empty() {
            out.push(CheckDef::no_key(GROUP_AI, "KLIPY", "/gif"));
        } else {
            out.push(CheckDef {
                group: GROUP_AI,
                name: "KLIPY".to_string(),
                used_by: "/gif",
                probe: Some(ProbeKind::Get {
                    url: format!(
                        "https://api.klipy.com/api/v1/{}/gifs/search?q=xin%20chao&per_page=1&content_filter=high",
                        ai.klipy_api_key.trim()
                    ),
                    warn_400: false,
                }),
            });
        }
        // Provider thêm (DeepSeek/Grok/Ollama...) — chỉ khi đủ
        // NAME+KEY+MODEL (config loader đã lọc, đây là chốt chặn 2).
        for extra in &ai.extra_providers {
            if extra.name.trim().is_empty()
                || extra.api_key.trim().is_empty()
                || extra.model.trim().is_empty()
            {
                continue;
            }
            let base = trim_base(&extra.base_url);
            let base = if base.is_empty() {
                config::ASK_DEFAULT_OPENAI_BASE_URL.to_string()
            } else {
                base
            };
            out.push(CheckDef {
                group: GROUP_AI,
                name: extra.name.trim().to_string(),
                used_by: "/ask",
                probe: Some(ProbeKind::GetBearer {
                    url: format!("{base}/models"),
                    key: extra.api_key.clone(),
                }),
            });
        }
    }
    if filter.includes(GROUP_MEDIA) {
        out.push(CheckDef {
            group: GROUP_MEDIA,
            name: "SoundCloud".to_string(),
            used_by: "/scl",
            probe: Some(ProbeKind::SoundCloud),
        });
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "DuckDuckGo",
            "/gif",
            "https://duckduckgo.com/?q=xin%20chao&iax=images&ia=images",
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "Pinterest",
            "/pin",
            "https://www.pinterest.com/search/pins/?q=xin%20chao",
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "Mixkit",
            "/vdgirl",
            "https://assets.mixkit.co/videos/1012/1012-360.mp4",
        ));
        // Paste riêng trên server panel của bot (thay paste ngoài):
        // probe GET {base}/paste — trả JSON {"status":"ok",...}.
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "Paste riêng",
            "/adc",
            &format!("{}/paste", trim_base(paste_base_url)),
        ));
        // Facebook oEmbed (như /infofb): 400 → WARN (cần token).
        out.push(CheckDef {
            group: GROUP_MEDIA,
            name: "Facebook".to_string(),
            used_by: "/infofb",
            probe: Some(ProbeKind::Get {
                url: "https://www.facebook.com/plugins/oembed?url=https%3A%2F%2Fwww.facebook.com%2Ffacebook"
                    .to_string(),
                warn_400: true,
            }),
        });
        // Discord-decor (API RIÊNG, nhóm F): khung /stk 1–170 đã mirror
        // về repo Discord-decor của user — check đúng file mirror (khung
        // tĩnh 65, TỒN TẠI). KHÔNG probe khung Premium 201: 20 file
        // Premium chưa mirror nên probe 201 sẽ 404. (Khung 221+ của
        // /get dis vẫn tải từ CDN rồi cache local.)
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "Discord-decor",
            "/stk",
            format!(
                "{}/4_a_f3af281c65cf0cf590e9e1f59e9c6cf6.png",
                crate::autocmds::STK_RAW_BASE_URL
            ),
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "elwey.fr",
            "/get",
            "https://elwey.fr/decorations/",
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "Imgur",
            "/autosend",
            "https://i.imgur.com/WgrgquD.gif",
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "YouTube",
            "/getlink",
            "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ&format=json",
        ));
        out.push(CheckDef::get(
            GROUP_MEDIA,
            "TikTok",
            "/tiktok",
            "https://www.tiktok.com/",
        ));
    }
    if filter.includes(GROUP_ZALO) {
        // Zalo Core + Sticker CDN: probe HTTP/Zalo ở checkapi_run
        // (keep_alive cần bot, không spawn được vào JoinSet vì borrow);
        // ở đây chỉ ghi 1 check HTTP, Zalo Core thêm sau. Google TTS
        // đã bỏ — thay bằng TTS local ở nhóm Khác (nhóm C).
        out.push(CheckDef::get(
            GROUP_ZALO,
            "Zalo Sticker CDN",
            "/spamsticker",
            "https://stickers.zaloapp.com/sticker",
        ));
    }
    if filter.includes(GROUP_OTHER) {
        out.push(CheckDef::get(
            GROUP_OTHER,
            "LRCLIB",
            "/lyric",
            "https://lrclib.net/api/search?track_name=hello",
        ));
        // Từ điển local (nhóm B) — probe local, không HTTP (xem
        // `local_dict_lookup`); check ngoài dict.minhqnd.com đã bỏ.
        out.push(CheckDef {
            group: GROUP_OTHER,
            name: "Từ điển (local)".to_string(),
            used_by: "/ghepchu",
            probe: Some(ProbeKind::LocalDict),
        });
        // TTS local (nhóm C) — chỉ kiểm tra lệnh `say` trong PATH
        // (macOS sẵn có, không cài thêm); check ngoài Google TTS đã bỏ.
        out.push(CheckDef {
            group: GROUP_OTHER,
            name: "TTS (local)".to_string(),
            used_by: "/noi",
            probe: Some(ProbeKind::LocalTts),
        });
        // JT-API riêng (service mới apps/jt-api, cổng mặc định 8001) —
        // base_url từ config `services.jt_api_base_url` (xem `jt_api_base`);
        // trống = chưa cấu hình → CHƯA CẤU HÌNH, không tính FAIL.
        match jt_api_base(jt_api_base_url) {
            Some(base) => out.push(CheckDef::get(
                GROUP_OTHER,
                "JT-API (riêng)",
                "/jt-api",
                format!("{base}/health"),
            )),
            None => out.push(CheckDef::no_key(GROUP_OTHER, "JT-API (riêng)", "/jt-api")),
        }
    }
    out
}

/// Chạy 1 probe HTTP (chỉ đọc status, không đọc body để khỏi tải file
/// lớn như video Mixkit / GIF Imgur).
async fn run_http_probe(
    http: &reqwest::Client,
    probe: &ProbeKind,
) -> (CheckStatus, String) {
    let req = match probe {
        ProbeKind::Get { url, .. } => http.get(url),
        ProbeKind::GetBearer { url, key } => {
            http.get(url).bearer_auth(key)
        }
        ProbeKind::GetApiKeyHeader { url, header, key } => {
            http.get(url).header(*header, key.as_str())
        }
        ProbeKind::SoundCloud => unreachable!("SoundCloud chạy nhánh riêng"),
        ProbeKind::LocalDict | ProbeKind::LocalTts => {
            unreachable!("probe local chạy nhánh riêng")
        }
    };
    let warn_400 = matches!(probe, ProbeKind::Get { warn_400, .. } if *warn_400);
    match req.send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            classify_http_status(code, warn_400)
        }
        Err(e) => {
            if e.is_timeout() {
                (CheckStatus::Fail, "TIMEOUT 5s".to_string())
            } else {
                (CheckStatus::Fail, "LỖI MẠNG".to_string())
            }
        }
    }
}

/// Chạy 1 check (kèm timeout 5s) — dùng trong JoinSet.
async fn run_one(
    http: reqwest::Client,
    def: CheckDef,
    index: usize,
) -> (usize, ApiCheck) {
    let started = Instant::now();
    let Some(probe) = &def.probe else {
        return (
            index,
            ApiCheck::new(def.group, def.name, def.used_by, CheckStatus::NoKey, 0, "NO KEY"),
        );
    };
    let (status, detail) = match probe {
        ProbeKind::SoundCloud => {
            // Như /scl: search thật (discovery + cache client_id).
            // Hết 5s thì TIMEOUT; lỗi thì chỉ lấy mã HTTP trong chuỗi
            // lỗi (nếu có), không đưa chuỗi lỗi ra ngoài.
            let fut = music::soundcloud::search(&http, "nhac", Some(1));
            match tokio::time::timeout(CHECKAPI_TIMEOUT, fut).await {
                Err(_) => (CheckStatus::Fail, "TIMEOUT 5s".to_string()),
                Ok(Ok(tracks)) => {
                    if tracks.is_empty() {
                        (CheckStatus::Warn, "KHÔNG TRẢ BÀI NÀO".to_string())
                    } else {
                        (CheckStatus::Ok, "200 OK".to_string())
                    }
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    match http_code_in_error(&msg) {
                        Some(code) => classify_http_status(code, false),
                        None => (CheckStatus::Fail, "LỖI API".to_string()),
                    }
                }
            }
        }
        ProbeKind::LocalDict => {
            if local_dict_lookup(LOCAL_DICT_SAMPLE_WORD) {
                (CheckStatus::Ok, "TÌM THẤY TỪ".to_string())
            } else {
                (CheckStatus::Fail, "KHÔNG CÓ TỪ".to_string())
            }
        }
        ProbeKind::LocalTts => {
            // `say` là lệnh macOS sẵn có — không có thì CHƯA CẤU HÌNH
            // (không tính FAIL), không bao giờ báo SỐNG sai.
            if local_tts_available() {
                (CheckStatus::Ok, "CÓ say".to_string())
            } else {
                (CheckStatus::NoKey, "KHÔNG CÓ say".to_string())
            }
        }
        _ => {
            let fut = run_http_probe(&http, probe);
            match tokio::time::timeout(CHECKAPI_TIMEOUT, fut).await {
                Err(_) => (CheckStatus::Fail, "TIMEOUT 5s".to_string()),
                Ok(r) => r,
            }
        }
    };
    (
        index,
        ApiCheck::new(
            def.group,
            def.name,
            def.used_by,
            status,
            started.elapsed().as_millis() as u64,
            detail,
        ),
    )
}

/// Check Zalo Core: phiên đăng nhập còn hiệu lực không.
/// `None` (chưa login) → FAIL "CHƯA ĐĂNG NHẬP" — không phải NoKey
/// (Zalo không phải API cấu hình bằng key).
async fn run_zalo_core(bot: Option<&zalo::ZaloBot>) -> ApiCheck {
    let started = Instant::now();
    let Some(bot) = bot else {
        return ApiCheck::new(
            GROUP_ZALO,
            "Zalo Core",
            "/bot",
            CheckStatus::Fail,
            0,
            "CHƯA ĐĂNG NHẬP",
        );
    };
    match tokio::time::timeout(CHECKAPI_TIMEOUT, bot.keep_alive()).await {
        Err(_) => ApiCheck::new(
            GROUP_ZALO,
            "Zalo Core",
            "/bot",
            CheckStatus::Fail,
            started.elapsed().as_millis() as u64,
            "TIMEOUT 5s",
        ),
        Ok(Ok(())) => ApiCheck::new(
            GROUP_ZALO,
            "Zalo Core",
            "/bot",
            CheckStatus::Ok,
            started.elapsed().as_millis() as u64,
            "PHIÊN CÒN HIỆU LỰC",
        ),
        Ok(Err(_)) => ApiCheck::new(
            GROUP_ZALO,
            "Zalo Core",
            "/bot",
            CheckStatus::Fail,
            started.elapsed().as_millis() as u64,
            "LỖI PHIÊN",
        ),
    }
}

/// Chạy /checkapi: lọc nhóm → chạy song song → thẻ Canvas + caption.
/// `bot` là None khi router chưa gắn ZaloBot đã login.
/// `paste_base_url`: base URL server panel để probe kho paste riêng.
/// `jt_api_base_url`: base URL service JT-API riêng
/// (`services.jt_api_base_url`, trống = chưa cấu hình).
pub async fn checkapi_run(
    http: &reqwest::Client,
    ai: &config::AiConfig,
    paste_base_url: &str,
    jt_api_base_url: &str,
    args: &[String],
    bot: Option<&zalo::ZaloBot>,
) -> CheckApiOutcome {
    let Some(filter) = parse_filter(args) else {
        return CheckApiOutcome::Text(CHECKAPI_USAGE.to_string());
    };
    let defs = build_checks(ai, filter, paste_base_url, jt_api_base_url);
    // Zalo Core chạy riêng (borrow bot, không spawn vào JoinSet);
    // các check còn lại chạy song song, mỗi cái timeout 5s.
    let need_zalo_core = filter.includes(GROUP_ZALO);
    let zalo_fut = async {
        if need_zalo_core {
            Some(run_zalo_core(bot).await)
        } else {
            None
        }
    };
    let drain = async {
        let mut set: JoinSet<(usize, ApiCheck)> = JoinSet::new();
        for (index, def) in defs.into_iter().enumerate() {
            let client = http.clone();
            set.spawn(async move { run_one(client, def, index).await });
        }
        let mut out: Vec<(usize, ApiCheck)> = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Ok(item) = res {
                out.push(item);
            }
        }
        out
    };
    let (mut indexed, zalo_core) = tokio::join!(drain, zalo_fut);
    indexed.sort_by_key(|(i, _)| *i);
    let mut checks: Vec<ApiCheck> = indexed.into_iter().map(|(_, c)| c).collect();
    // Zalo Core đứng đầu nhóm Zalo (trước Sticker CDN).
    if let Some(zalo) = zalo_core {
        let pos = checks
            .iter()
            .position(|c| c.group == GROUP_ZALO)
            .unwrap_or(checks.len());
        checks.insert(pos, zalo);
    }
    let summary = summarize(&checks);
    let caption = checks_text(&checks, &summary, filter);
    let spec = checkapi_spec(&checks, filter);
    CheckApiOutcome::Card { spec, caption }
}

/// Caption đầy đủ — gửi kèm ảnh card trong cùng 1 tin (listen.rs).
/// Không chứa tag (listen gắn).
pub fn checks_text(checks: &[ApiCheck], summary: &CheckSummary, filter: CheckFilter) -> String {
    let mut lines: Vec<String> = Vec::new();
    let scope = match filter {
        CheckFilter::All => "TẤT CẢ API".to_string(),
        CheckFilter::Ai => "NHÓM AI".to_string(),
        CheckFilter::Media => "NHÓM MEDIA".to_string(),
        CheckFilter::Zalo => "NHÓM ZALO".to_string(),
    };
    lines.push(format!(
        "KIỂM TRA API · {} · {}/{} SỐNG · TB {}ms",
        scope, summary.ok, summary.total, summary.avg_ms
    ));
    lines.push(format!(
        "Sống {} · Cảnh báo {} · Lỗi {} · Chưa cấu hình {} · Tổng {}",
        summary.ok, summary.warn, summary.fail, summary.nokey, summary.total
    ));
    for group in [GROUP_AI, GROUP_MEDIA, GROUP_ZALO, GROUP_OTHER] {
        let group_checks: Vec<&ApiCheck> =
            checks.iter().filter(|c| c.group == group).collect();
        if group_checks.is_empty() {
            continue;
        }
        let ok_n = group_checks
            .iter()
            .filter(|c| c.status == CheckStatus::Ok)
            .count();
        lines.push(format!(
            "— {} · {}/{} sống —",
            group,
            ok_n,
            group_checks.len()
        ));
        for c in group_checks {
            lines.push(format!(
                "{} {} · {}ms · {} · {}",
                c.status.mark(),
                c.name,
                c.ms,
                c.used_by,
                c.detail
            ));
        }
    }
    lines.push("Gõ /checkapi ai | media | zalo để chỉ kiểm tra 1 nhóm.".to_string());
    lines.join("\n")
}

/// Spec JSON cho thẻ Canvas (`type: "checkapi-card"` — renderer ở canvas).
pub fn checkapi_spec(checks: &[ApiCheck], filter: CheckFilter) -> Value {
    let arr: Vec<Value> = checks
        .iter()
        .map(|c| {
            json!({
                "group": c.group,
                "name": c.name,
                "usedBy": c.used_by,
                "status": c.status.as_str(),
                "ms": c.ms,
                "detail": c.detail,
            })
        })
        .collect();
    json!({
        "type": "checkapi-card",
        "filter": filter.as_str(),
        "checks": arr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::AiProviderConfig;

    fn ai_no_keys() -> config::AiConfig {
        config::AiConfig {
            openai_api_key: String::new(),
            gemini_api_key: String::new(),
            klipy_api_key: String::new(),
            extra_providers: vec![],
            ..Default::default()
        }
    }

    fn sample_checks() -> Vec<ApiCheck> {
        vec![
            ApiCheck::new(GROUP_AI, "OpenAI", "/ask", CheckStatus::Ok, 120, "200 OK"),
            ApiCheck::new(GROUP_AI, "Gemini", "/ask", CheckStatus::Warn, 300, "HTTP 401"),
            ApiCheck::new(GROUP_AI, "KLIPY", "/gif", CheckStatus::NoKey, 0, "NO KEY"),
            ApiCheck::new(GROUP_MEDIA, "SoundCloud", "/scl", CheckStatus::Fail, 5000, "TIMEOUT 5s"),
        ]
    }

    #[test]
    fn parse_filter_nhan_dung_nhom() {
        assert_eq!(parse_filter(&[]), Some(CheckFilter::All));
        assert_eq!(parse_filter(&["ai".to_string()]), Some(CheckFilter::Ai));
        assert_eq!(parse_filter(&["AI".to_string()]), Some(CheckFilter::Ai));
        assert_eq!(parse_filter(&["media".to_string()]), Some(CheckFilter::Media));
        assert_eq!(parse_filter(&["zalo".to_string()]), Some(CheckFilter::Zalo));
        assert_eq!(parse_filter(&["khac".to_string()]), None);
        assert_eq!(parse_filter(&["xyz".to_string()]), None);
    }

    #[test]
    fn build_checks_khong_key_thi_chua_cau_hinh_khong_fail() {
        let ai = ai_no_keys();
        let defs = build_checks(&ai, CheckFilter::Ai, "http://localhost:8000", "");
        assert_eq!(defs.len(), 3, "AI không provider thêm = 3 check");
        assert!(defs.iter().all(|d| d.probe.is_none()));
        // 19 defs + Zalo Core (chạy riêng, không nằm trong defs) = 20 check lúc chạy.
        let all = build_checks(&ai, CheckFilter::All, "http://localhost:8000", "");
        assert_eq!(all.len(), 19, "defs = 19, + Zalo Core = 20 check lúc chạy");
        assert_eq!(
            all.iter().filter(|d| d.group == GROUP_MEDIA).count(),
            11,
            "Media = SoundCloud + DuckDuckGo + Pinterest + Mixkit + Paste riêng + Facebook + Discord-decor + elwey.fr + Imgur + YouTube + TikTok"
        );
        assert_eq!(
            all.iter().filter(|d| d.group == GROUP_ZALO).count(),
            1,
            "Zalo Core chạy riêng, không nằm trong defs (Google TTS đã bỏ)"
        );
        assert_eq!(
            all.iter().filter(|d| d.group == GROUP_OTHER).count(),
            4,
            "Khác = LRCLIB + Từ điển (local) + TTS (local) + JT-API (riêng)"
        );
    }

    #[test]
    fn build_checks_provider_them_chi_hien_khi_du_name_key_model() {
        let mut ai = ai_no_keys();
        ai.extra_providers = vec![
            AiProviderConfig {
                name: "DeepSeek".to_string(),
                api_key: "deepseek-key".to_string(),
                model: "deepseek-chat".to_string(),
                base_url: "https://api.deepseek.com/v1".to_string(),
            },
            // Thiếu model → không hiện.
            AiProviderConfig {
                name: "ThieuModel".to_string(),
                api_key: "k".to_string(),
                model: "".to_string(),
                base_url: "".to_string(),
            },
            // Thiếu key → không hiện.
            AiProviderConfig {
                name: "ThieuKey".to_string(),
                api_key: String::new(),
                model: "x".to_string(),
                base_url: "".to_string(),
            },
        ];
        let defs = build_checks(&ai, CheckFilter::Ai, "http://localhost:8000", "");
        assert_eq!(defs.len(), 4, "AI = 3 cố định + 1 provider thêm đủ điều kiện");
        assert!(defs.iter().any(|d| d.name == "DeepSeek"));
        assert!(!defs.iter().any(|d| d.name == "ThieuModel"));
        assert!(!defs.iter().any(|d| d.name == "ThieuKey"));
        let all = build_checks(&ai, CheckFilter::All, "http://localhost:8000", "");
        assert_eq!(all.len(), 20, "19 defs + 1 provider thêm; + Zalo Core = 21 lúc chạy");
    }

    #[test]
    fn classify_http_status_dung_bang() {
        assert_eq!(classify_http_status(200, false), (CheckStatus::Ok, "200 OK".to_string()));
        assert_eq!(
            classify_http_status(206, false),
            (CheckStatus::Ok, "HTTP 206".to_string())
        );
        assert_eq!(
            classify_http_status(401, false),
            (CheckStatus::Warn, "HTTP 401".to_string())
        );
        assert_eq!(
            classify_http_status(403, false),
            (CheckStatus::Warn, "HTTP 403".to_string())
        );
        assert_eq!(
            classify_http_status(429, false),
            (CheckStatus::Warn, "HTTP 429".to_string())
        );
        assert_eq!(
            classify_http_status(400, true),
            (CheckStatus::Warn, "HTTP 400".to_string())
        );
        assert_eq!(
            classify_http_status(400, false),
            (CheckStatus::Fail, "HTTP 400".to_string())
        );
        assert_eq!(
            classify_http_status(500, false),
            (CheckStatus::Fail, "HTTP 500".to_string())
        );
    }

    #[test]
    fn summarize_dem_dung_va_tb_ms() {
        let s = summarize(&sample_checks());
        assert_eq!(s.ok, 1);
        assert_eq!(s.warn, 1);
        assert_eq!(s.fail, 1);
        assert_eq!(s.nokey, 1);
        assert_eq!(s.total, 4);
        assert_eq!(s.avg_ms, (120 + 300 + 0 + 5000) / 4);
        let empty = summarize(&[]);
        assert_eq!(empty.total, 0);
        assert_eq!(empty.avg_ms, 0);
    }

    #[test]
    fn checks_text_day_du_noi_dung_khong_lo_key() {
        let checks = sample_checks();
        let s = summarize(&checks);
        let text = checks_text(&checks, &s, CheckFilter::All);
        assert!(text.contains("KIỂM TRA API"));
        assert!(text.contains("1/4 SỐNG"));
        assert!(text.contains("✓ OK OpenAI · 120ms · /ask · 200 OK"));
        assert!(text.contains("⚠ WARN Gemini · 300ms · /ask · HTTP 401"));
        assert!(text.contains("○ CHƯA CẤU HÌNH KLIPY · 0ms · /gif · NO KEY"));
        assert!(text.contains("✗ FAIL SoundCloud · 5000ms · /scl · TIMEOUT 5s"));
        assert!(text.contains("— AI · 1/3 sống —"));
        assert!(!text.contains("sk-"), "caption không được chứa key");
    }

    #[test]
    fn checkapi_spec_dung_shape_renderer() {
        let checks = sample_checks();
        let spec = checkapi_spec(&checks, CheckFilter::All);
        assert_eq!(spec.get("type").and_then(|v| v.as_str()), Some("checkapi-card"));
        assert_eq!(spec.get("filter").and_then(|v| v.as_str()), Some("all"));
        let arr = spec.get("checks").and_then(|v| v.as_array()).unwrap();
        assert_eq!(arr.len(), 4);
        assert_eq!(arr[0].get("status").and_then(|v| v.as_str()), Some("ok"));
        assert_eq!(arr[1].get("status").and_then(|v| v.as_str()), Some("warn"));
        assert_eq!(arr[2].get("status").and_then(|v| v.as_str()), Some("nokey"));
        assert_eq!(arr[3].get("status").and_then(|v| v.as_str()), Some("fail"));
        assert_eq!(arr[0].get("ms").and_then(|v| v.as_u64()), Some(120));
    }

    #[test]
    fn status_badge_va_mark_khop_nhau() {
        assert_eq!(CheckStatus::Ok.badge(), "OK");
        assert_eq!(CheckStatus::Warn.badge(), "WARN");
        assert_eq!(CheckStatus::Fail.badge(), "FAIL");
        assert_eq!(CheckStatus::NoKey.badge(), "CHƯA CẤU HÌNH");
        assert_eq!(CheckStatus::Ok.as_str(), "ok");
        assert_eq!(CheckStatus::NoKey.as_str(), "nokey");
    }

    #[test]
    fn http_code_in_error_chi_lay_so() {
        assert_eq!(http_code_in_error("Network error: HTTP 401"), Some(401));
        assert_eq!(http_code_in_error("HTTP 503 Service Unavailable"), Some(503));
        assert_eq!(http_code_in_error("khong co ma"), None);
        assert_eq!(http_code_in_error("HTTP abc"), None);
    }

    #[test]
    fn check_local_nhom_khac_day_du() {
        let all = build_checks(&ai_no_keys(), CheckFilter::All, "http://localhost:8000", "");
        let other: Vec<&CheckDef> =
            all.iter().filter(|d| d.group == GROUP_OTHER).collect();
        assert_eq!(other.len(), 4);
        assert!(other.iter().any(|d| d.name == "LRCLIB"));
        assert!(other.iter().any(|d| d.name == "Từ điển (local)"));
        assert!(other.iter().any(|d| d.name == "TTS (local)"));
        assert!(other.iter().any(|d| d.name == "JT-API (riêng)"));
        // Từ điển local + TTS local là probe local, không phải GET HTTP.
        let dict = other
            .iter()
            .find(|d| d.name == "Từ điển (local)")
            .unwrap();
        assert!(matches!(dict.probe, Some(ProbeKind::LocalDict)));
        let tts = other.iter().find(|d| d.name == "TTS (local)").unwrap();
        assert!(matches!(tts.probe, Some(ProbeKind::LocalTts)));
        // Paste riêng (nhóm D) nằm ở nhóm Media, probe GET {base}/paste
        // (không phải check sức khỏe server ở nhóm Khác nữa).
        let media: Vec<&CheckDef> =
            all.iter().filter(|d| d.group == GROUP_MEDIA).collect();
        assert_eq!(media.len(), 11);
        let paste = media
            .iter()
            .find(|d| d.name == "Paste riêng")
            .expect("có check Paste riêng");
        match &paste.probe {
            Some(ProbeKind::Get { url, .. }) => {
                assert_eq!(url, "http://localhost:8000/paste");
            }
            _ => panic!("Paste riêng phải là GET {{base}}/paste"),
        }
        // Discord-decor probe khung tĩnh 65 TỒN TẠI (không phải Premium 201).
        let decor = media
            .iter()
            .find(|d| d.name == "Discord-decor")
            .expect("có check Discord-decor");
        match &decor.probe {
            Some(ProbeKind::Get { url, .. }) => {
                assert!(
                    url.ends_with("/4_a_f3af281c65cf0cf590e9e1f59e9c6cf6.png"),
                    "Discord-decor phải probe khung tĩnh 65: {url}"
                );
            }
            _ => panic!("Discord-decor phải là GET file khung tĩnh"),
        }
        // Không còn check ngoài Google TTS / dict.minhqnd.com / Ollama /
        // TikWM / Catbox / NoEmbed / dpaste / Pastebin / Discord CDN.
        assert!(!all.iter().any(|d| d.name == "Google TTS"));
        assert!(!all.iter().any(|d| d.name == "Từ điển"));
        assert!(!all.iter().any(|d| d.name.contains("Ollama")));
        assert!(!all.iter().any(|d| d.name == "TikWM"));
        assert!(!all.iter().any(|d| d.name == "Catbox"));
        assert!(!all.iter().any(|d| d.name == "NoEmbed"));
        assert!(!all.iter().any(|d| d.name == "dpaste"));
        assert!(!all.iter().any(|d| d.name == "Pastebin"));
        assert!(!all.iter().any(|d| d.name == "Discord CDN"));
        assert!(!all.iter().any(|d| d.name == "Paste (local)"));
    }

    #[test]
    fn tu_dien_local_tra_duoc_tu_mau_khong_http() {
        assert!(
            local_dict_lookup(LOCAL_DICT_SAMPLE_WORD),
            "từ mẫu phải có trong kho local"
        );
        assert!(!local_dict_lookup(""), "từ rỗng không tra được");
        assert!(
            !local_dict_lookup("zxqv từ không tồn tại"),
            "từ lạ không có trong kho local"
        );
    }

    #[test]
    fn jt_api_rieng_chua_cau_hinh_khi_thieu_base_url() {
        // Base URL đi qua config `services.jt_api_base_url` (router
        // truyền vào), không đọc env process nữa.
        let all = build_checks(&ai_no_keys(), CheckFilter::All, "http://localhost:8000", "");
        let jt = all
            .iter()
            .find(|d| d.name == "JT-API (riêng)")
            .expect("có check JT-API");
        assert_eq!(jt.group, GROUP_OTHER);
        assert!(
            jt.probe.is_none(),
            "thiếu jt_api_base_url → CHƯA CẤU HÌNH, không FAIL"
        );
        // Có base_url → GET {base}/health (bỏ dấu / cuối nếu có).
        let all2 = build_checks(
            &ai_no_keys(),
            CheckFilter::All,
            "http://localhost:8000",
            "http://localhost:8001/",
        );
        let jt2 = all2.iter().find(|d| d.name == "JT-API (riêng)").unwrap();
        match &jt2.probe {
            Some(ProbeKind::Get { url, .. }) => {
                assert_eq!(url, "http://localhost:8001/health");
            }
            _ => panic!("JT-API có base_url phải là GET /health"),
        }
    }

    #[test]
    fn tts_local_chi_kiem_tra_say_trong_path() {
        use std::ffi::OsStr;
        assert!(!find_say_in_path(OsStr::new("/khong/co/gi")));
        // Thư mục tạm có file `piper` giả → KHÔNG tính (chỉ `say`,
        // không cài thêm); thêm file `say` giả → tìm thấy.
        let dir = std::env::temp_dir()
            .join(format!("jt-checkapi-say-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("piper"), b"");
        assert!(
            !find_say_in_path(dir.as_os_str()),
            "chỉ say được tính, piper không tính"
        );
        let _ = std::fs::write(dir.join("say"), b"");
        assert!(find_say_in_path(dir.as_os_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
