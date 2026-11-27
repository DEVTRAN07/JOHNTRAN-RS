//! Ghép Chữ — port từ `native/game-core-rs/src/ghepchu_service.rs`
//! (bản Rust của JS `src/application/games/services/ghepchuService.js`
//! + `ghepchuRustAdapter.js`).
//!
//! Module này là **state machine thuần** (không HTTP, không Zalo):
//! chuẩn hóa đáp án, kho từ dự phòng, xáo chữ, vòng chơi 90 giây
//! (đúng +10 điểm, bỏ qua −5 giây), hết giờ, dừng ván. Việc lấy từ
//! qua API từ điển (`dict.minhqnd.com`) thuộc về adapter (`commands`:
//! `dict.rs`) — đúng tách lớp như JS (service Rust + helper JS làm HTTP).
//! Adapter chuẩn bị câu đố bằng [`prepare_puzzle`] rồi đưa vào
//! [`GhepchuStore::activate`]/[`GhepchuStore::advance`].
//!
//! Pool từ API (tối đa 160 mục, như JS `API_POOL_MAX`) nằm ở đây để
//! adapter và lệnh `nt words` cùng đọc; adapter nạp thêm ở chế độ nền.

use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Thời gian một ván Ghép Chữ (giây) — khớp `ROUND_SECONDS` của JS.
pub const ROUND_SECONDS: i64 = 90;
/// Điểm cho 1 đáp án đúng — khớp `CORRECT_POINTS` của JS.
pub const CORRECT_POINTS: i64 = 10;
/// Số giây bị trừ khi bỏ qua — khớp JS (`begin_skip` trừ 5.000ms).
pub const SKIP_PENALTY_SECONDS: i64 = 5;
/// Gợi ý in trên thẻ — khớp `HINT_TEXT` của JS.
pub const HINT_TEXT: &str = "Chữ cái VIẾT HOA là chữ cái đầu tiên của từ cần tìm!";
/// Phiên bản thẻ — khớp `ghepChuCardData.version` của JS.
pub const CARD_VERSION: &str = "1.0.2";
/// Cỡ tối đa pool từ API — khớp `API_POOL_MAX` của JS.
pub const API_POOL_MAX: usize = 160;
/// Số từ API tra tối đa mỗi lần nạp pool — khớp `API_LOOKUP_BATCH` của JS.
pub const API_LOOKUP_BATCH: usize = 8;


fn is_combining_mark(c: char) -> bool {
    ('\u{0300}'..='\u{036f}').contains(&c)
}

/// Chuẩn hóa đáp án: thường hóa + chỉ giữ chữ cái (bỏ dấu cách, dấu
/// câu, số) — port `normalize_answer` của native (bỏ bước NFC vì
/// Zalo gửi NFC precomposed; dấu tổ hợp rời nếu có thì bỏ, không tách từ).
pub fn normalize_answer(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphabetic() && !is_combining_mark(*c))
        .collect()
}

/// Chuẩn hóa cụm: thường hóa, chỉ giữ chữ cái + 1 dấu cách giữa các từ
/// — port `normalize_phrase` của native.
pub fn normalize_phrase(value: &str) -> String {
    let source = value.to_lowercase();
    let mut output = String::new();
    let mut pending_space = false;
    for character in source.chars() {
        if is_combining_mark(character) {
            continue;
        }
        if character.is_alphabetic() {
            if pending_space && !output.is_empty() {
                output.push(' ');
            }
            output.push(character);
            pending_space = false;
        } else {
            pending_space = true;
        }
    }
    output.trim().to_string()
}

/// Cụm có chơi được không: 2–3 từ, 5–14 chữ cái, mỗi từ 1–9 chữ —
/// port `is_playable_phrase` của native.
pub fn is_playable_phrase(value: &str) -> bool {
    let phrase = normalize_phrase(value);
    let words: Vec<&str> = phrase.split_whitespace().collect();
    if !(2..=3).contains(&words.len()) {
        return false;
    }
    let letters = phrase.chars().filter(|c| c.is_alphabetic()).count();
    (5..=14).contains(&letters)
        && words
            .iter()
            .all(|word| (1..=9).contains(&word.chars().count()))
}

/// Chữ cái của đáp án cho thẻ: chữ đầu mỗi từ VIẾT HOA, còn lại giữ
/// nguyên — port `format_puzzle_letters` của native.
pub fn format_puzzle_letters(value: &str) -> Vec<String> {
    let phrase = normalize_phrase(value);
    let mut letters = Vec::new();
    for word in phrase.split_whitespace() {
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            letters.push(first.to_uppercase().collect());
            letters.extend(characters.map(|character| character.to_string()));
        }
    }
    letters
}

/// Xáo chữ bằng RNG của caller; nếu xáo xong vẫn đúng thứ tự gốc thì
/// xoay trái 1 (native làm vậy để câu đố không lộ đáp án).
pub fn shuffle_letters<R: Rng>(letters: &[String], rng: &mut R) -> Vec<String> {
    let mut shuffled = letters.to_vec();
    shuffled.shuffle(rng);
    if shuffled.len() > 1 && shuffled == letters {
        shuffled.rotate_left(1);
    }
    shuffled
}

/// Một mục từ (API hoặc kho dự phòng) dùng làm đáp án câu đố.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictEntry {
    pub answer: String,
    pub definition: String,
    #[serde(default = "default_dict_source")]
    pub dictionary_source: String,
    #[serde(default = "default_entry_source")]
    pub source: String,
}

fn default_dict_source() -> String {
    "dict.minhqnd.com".to_string()
}

fn default_entry_source() -> String {
    "api".to_string()
}

impl DictEntry {
    pub fn fallback(answer: &str, definition: &str) -> Self {
        DictEntry {
            answer: normalize_phrase(answer),
            definition: definition.to_string(),
            dictionary_source: "Kho dự phòng JOHNTRAN".to_string(),
            source: "fallback".to_string(),
        }
    }
}

/// Kho từ dự phòng (30 mục, có nghĩa) — port `FALLBACK_WORD_BANK`.
pub const FALLBACK_WORD_BANK: &[(&str, &str)] = &[
    ("trí tuệ", "Khả năng suy nghĩ, hiểu biết và nhận thức."),
    ("học sinh", "Người học tập tại trường phổ thông."),
    ("mặt trời", "Ngôi sao chiếu sáng và sưởi ấm Trái Đất."),
    ("bầu trời", "Khoảng không gian rộng lớn phía trên chúng ta."),
    ("máy tính", "Thiết bị dùng để xử lý thông tin và dữ liệu."),
    ("bông hoa", "Bộ phận thường có màu sắc đẹp của cây."),
    ("cây xanh", "Thực vật có thân, cành và lá."),
    ("tình bạn", "Mối quan hệ thân thiết giữa những người quý mến nhau."),
    ("sáng tạo", "Tạo ra ý tưởng hoặc sản phẩm mới mẻ."),
    ("kiên trì", "Bền bỉ theo đuổi mục tiêu, không dễ bỏ cuộc."),
    ("thành công", "Đạt được kết quả tốt như mong muốn."),
    ("hạnh phúc", "Trạng thái vui vẻ và hài lòng trong cuộc sống."),
    ("đại dương", "Vùng biển rộng lớn bao phủ phần lớn Trái Đất."),
    ("quả bóng", "Dụng cụ hình tròn thường dùng trong thể thao."),
    ("cánh đồng", "Khu đất rộng dùng để trồng lúa hoặc hoa màu."),
    ("đồng hồ", "Vật dụng dùng để xem giờ."),
    ("ngôi sao", "Thiên thể phát sáng trên bầu trời đêm."),
    ("mùa hè", "Mùa nóng nhất trong năm ở miền Bắc Việt Nam."),
    ("việt nam", "Tên đất nước hình chữ S."),
    ("trường học", "Nơi thầy cô dạy và học sinh học tập."),
    ("gia đình", "Nơi có những người thân yêu cùng gắn bó."),
    ("bình minh", "Khoảnh khắc mặt trời bắt đầu mọc."),
    ("hoàng hôn", "Khoảnh khắc mặt trời lặn cuối ngày."),
    ("âm nhạc", "Nghệ thuật sử dụng âm thanh và giai điệu."),
    ("thư viện", "Nơi lưu giữ và cho mượn sách."),
    ("bảo vệ", "Giữ gìn để tránh bị tổn hại."),
    ("lòng tốt", "Sự tử tế và sẵn lòng giúp đỡ người khác."),
    ("ước mơ", "Điều đẹp đẽ mà mỗi người mong muốn đạt được."),
    ("khám phá", "Tìm hiểu điều mới lạ chưa biết."),
    ("môi trường", "Không gian sống của con người và sinh vật."),
];

const SUGGESTION_PREFIXES: &[&str] = &[
    "trí",
    "học",
    "mặt",
    "bầu",
    "máy",
    "bông",
    "cây",
    "tình",
    "sáng",
    "kiên",
    "thành",
    "hạnh",
    "đại",
    "quả",
    "cánh",
    "đồng",
    "ngôi",
    "mùa",
    "việt",
    "trường",
    "gia",
    "bình",
    "hoàng",
    "âm",
    "thư",
    "bảo",
    "lòng",
    "ước",
    "khám",
    "môi",
    "sinh",
    "đất",
    "nước",
    "con",
    "người",
    "văn",
    "lịch",
    "thiên",
    "nhiên",
    "tâm",
    "phong",
    "đẹp",
    "yêu",
    "quê",
    "hương",
    "sức",
    "khỏe",
    "thể",
    "thao",
    "học",
    "tập",
    "lao",
    "động",
    "hữu",
    "bạn",
    "bè",
    "chăm",
    "chỉ",
    "trung",
    "thực",
    "dũng",
    "cảm",
    "tự",
    "tin",
    "khoa",
    "học",
    "kỹ",
    "thuật",
    "công",
    "nghệ",
    "điện",
    "thoại",
    "phần",
    "mềm",
    "động",
    "vật",
    "thực",
    "vật",
    "núi",
    "rừng",
    "sông",
    "suối",
    "biển",
    "đảo",
    "mưa",
    "nắng",
    "gió",
    "bão",
    "mây",
    "sấm",
    "chớp",
    "lửa",
    "đá",
    "cát",
];

/// Chọn 1 mục dự phòng chưa dùng (theo `used` đã chuẩn hóa); hết thì
/// quay vòng lại từ đầu — port `select_fallback_entry` của native.
pub fn select_fallback_entry<R: Rng>(used: &HashSet<String>, rng: &mut R) -> DictEntry {
    let all: Vec<DictEntry> = FALLBACK_WORD_BANK
        .iter()
        .map(|(answer, definition)| DictEntry::fallback(answer, definition))
        .collect();
    let available: Vec<&DictEntry> = all
        .iter()
        .filter(|entry| !used.contains(&normalize_answer(&entry.answer)))
        .collect();
    let pool: Vec<&DictEntry> = if available.is_empty() {
        all.iter().collect()
    } else {
        available
    };
    (*pool[rng.gen_range(0..pool.len())]).clone()
}

/// Chọn 1 mục API chưa dùng; hết thì `None` (caller rơi về dự phòng)
/// — port `select_api_entry` của native.
pub fn select_api_entry<R: Rng>(
    entries: &[DictEntry],
    used: &HashSet<String>,
    rng: &mut R,
) -> Option<DictEntry> {
    let available: Vec<&DictEntry> = entries
        .iter()
        .filter(|entry| !used.contains(&normalize_answer(&entry.answer)))
        .collect();
    if available.is_empty() {
        return None;
    }
    Some((*available[rng.gen_range(0..available.len())]).clone())
}

/// Tiền tố gợi ý đã xáo (tối đa `limit`, không trùng) — port
/// `select_suggestion_prefixes` của native (dùng cho nạp pool API).
pub fn select_suggestion_prefixes<R: Rng>(limit: usize, rng: &mut R) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut prefixes: Vec<String> = SUGGESTION_PREFIXES
        .iter()
        .filter_map(|prefix| {
            let value = (*prefix).to_string();
            if seen.insert(value.clone()) {
                Some(value)
            } else {
                None
            }
        })
        .collect();
    prefixes.shuffle(rng);
    prefixes.truncate(limit);
    prefixes
}

/// Trích các từ chơi được từ payload trả về của API suggest/lookup —
/// port `extract_suggestion_words` của native (nhận nhiều shape).
pub fn extract_suggestion_words(payload: &Value) -> Vec<String> {
    let mut containers: Vec<&Value> = vec![payload];
    for key in ["suggestions", "results", "words", "items"] {
        if let Some(value) = payload.get(key) {
            containers.push(value);
        }
    }
    if let Some(data) = payload.get("data") {
        containers.push(data);
        for key in ["suggestions", "results", "words", "items"] {
            if let Some(value) = data.get(key) {
                containers.push(value);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut words = Vec::new();
    for container in containers {
        let Some(items) = container.as_array() else {
            continue;
        };
        for item in items {
            let candidate = if let Some(value) = item.as_str() {
                Some(value.to_string())
            } else {
                ["word", "term", "value", "text", "label", "suggestion"]
                    .iter()
                    .find_map(|key| item.get(key).and_then(Value::as_str))
                    .map(str::to_string)
            };
            let Some(candidate) = candidate.map(|value| value.trim().to_string()).filter(|value| !value.is_empty()) else {
                continue;
            };
            let phrase = normalize_phrase(&candidate);
            if is_playable_phrase(&phrase) && seen.insert(phrase.clone()) {
                words.push(phrase);
            }
        }
    }
    words
}

// ── Pool từ API (bộ nhớ, tối đa 160 mục) ───────────────────────────────

static API_POOL: std::sync::LazyLock<Mutex<HashMap<String, DictEntry>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn pool() -> &'static Mutex<HashMap<String, DictEntry>> {
    &API_POOL
}

/// Thêm 1 mục API vào pool (không vượt `API_POOL_MAX`).
pub fn api_pool_insert(entry: DictEntry) -> bool {
    let mut guard = pool().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= API_POOL_MAX && !guard.contains_key(&normalize_answer(&entry.answer)) {
        return false;
    }
    guard.insert(normalize_answer(&entry.answer), entry);
    true
}

/// Tất cả mục API đang có trong pool.
pub fn api_pool_entries() -> Vec<DictEntry> {
    pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect()
}

/// Số mục API trong pool (cho `nt words`).
pub fn api_pool_len() -> usize {
    pool().lock().unwrap_or_else(|e| e.into_inner()).len()
}

#[cfg(test)]
pub fn api_pool_clear_for_test() {
    pool().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Thống kê kho từ cho `nt words` — khớp `getDictionaryStats` của JS.
pub fn dictionary_stats() -> Value {
    let api_cached = api_pool_len();
    let fallback_words = FALLBACK_WORD_BANK.len();
    let mut total: HashSet<String> = FALLBACK_WORD_BANK
        .iter()
        .map(|(answer, _)| normalize_answer(answer))
        .collect();
    for entry in api_pool_entries() {
        total.insert(normalize_answer(&entry.answer));
    }
    json!({
        "apiCached": api_cached,
        "fallbackWords": fallback_words,
        "totalCached": total.len(),
        "apiPoolLimit": API_POOL_MAX,
        "source": "dict.minhqnd.com",
    })
}

// ── Câu đố ─────────────────────────────────────────────────────────────

/// Một câu đố Ghép Chữ đã chuẩn bị xong (đáp án + chữ đã xáo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhepchuPuzzle {
    pub answer: String,
    pub definition: String,
    pub dictionary_source: String,
    pub source: String,
    pub letters: Vec<String>,
    pub clue: String,
}

/// Dựng câu đố từ 1 mục từ: xáo chữ (đảm bảo khác thứ tự gốc) —
/// port `build_puzzle` + `shuffleLetters` của JS.
pub fn build_puzzle<R: Rng>(entry: &DictEntry, rng: &mut R) -> Option<GhepchuPuzzle> {
    let answer = normalize_phrase(&entry.answer);
    if !is_playable_phrase(&answer) {
        return None;
    }
    let letters = format_puzzle_letters(&answer);
    if letters.is_empty() {
        return None;
    }
    let shuffled = shuffle_letters(&letters, rng);
    Some(GhepchuPuzzle {
        answer,
        definition: entry.definition.clone(),
        dictionary_source: if entry.dictionary_source.is_empty() {
            "dict.minhqnd.com".to_string()
        } else {
            entry.dictionary_source.clone()
        },
        source: if entry.source.is_empty() {
            "api".to_string()
        } else {
            entry.source.clone()
        },
        letters: shuffled,
        clue: HINT_TEXT.to_string(),
    })
}

/// Chuẩn bị câu đố mới: ưu tiên mục API chưa dùng, hết thì kho dự
/// phòng — port `preparePuzzle` của JS (phần chọn entry; HTTP do adapter).
pub fn prepare_puzzle<R: Rng>(used: &HashSet<String>, rng: &mut R) -> GhepchuPuzzle {
    let entries = api_pool_entries();
    let entry = select_api_entry(&entries, used, rng)
        .unwrap_or_else(|| select_fallback_entry(used, rng));
    build_puzzle(&entry, rng).expect("mục từ đã lọc playable phải dựng được câu đố")
}

// ── Phiên chơi ─────────────────────────────────────────────────────────

/// Trạng thái phiên — khớp `status` của JS (`starting`/`active`/
/// `finished`/`stopped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GhepchuStatus {
    Starting,
    Active,
    Finished,
    Stopped,
}

/// Một ván Ghép Chữ trong nhóm (1 người chơi, 90 giây).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GhepchuSession {
    pub thread_id: String,
    pub session_token: u64,
    pub player_id: String,
    pub player_name: String,
    pub status: GhepchuStatus,
    pub score: i64,
    pub streak: i64,
    pub best_streak: i64,
    pub correct: i64,
    pub skipped: i64,
    pub wrong: i64,
    pub round: i64,
    pub used_answers: HashSet<String>,
    pub puzzle: Option<GhepchuPuzzle>,
    pub started_at_ms: i64,
    pub ends_at_ms: i64,
    pub expiry_token: u64,
    pub processing: bool,
    pub reply_pending: bool,
    /// Vòng mà lần báo sai gần nhất đã gửi (JS chỉ báo sai 1 lần/vòng).
    pub last_wrong_round: Option<i64>,
    pub finished_at_ms: Option<i64>,
}

impl GhepchuSession {
    /// Số giây còn lại (làm tròn lên như JS `remainingSeconds`).
    pub fn remaining_seconds(&self, now_ms: i64) -> i64 {
        let diff = self.ends_at_ms.saturating_sub(now_ms);
        if diff <= 0 {
            0
        } else {
            (diff + 999) / 1_000
        }
    }
}

/// Kết quả nộp đáp án — khớp các `code` của JS (`WRONG`/`TIME_UP`/
/// `BUSY`/`NO_GAME`/`NOT_PLAYER`/`PREPARE_NEXT`).
#[derive(Debug, Clone)]
pub enum GhepchuSubmit {
    /// Đúng: chờ adapter chuẩn bị câu đố tiếp theo.
    Correct {
        session: GhepchuSession,
        completed_answer: String,
        points: i64,
    },
    Wrong {
        session: GhepchuSession,
        remaining: i64,
    },
    TimeUp {
        session: GhepchuSession,
    },
    Busy,
    NoGame,
    NotPlayer,
}

/// Kết quả bỏ qua — khớp `begin_skip` của native.
#[derive(Debug, Clone)]
pub enum GhepchuSkip {
    /// Đã bỏ qua, chờ câu đố tiếp theo (trừ 5s).
    Next {
        session: GhepchuSession,
        skipped_answer: String,
        remaining: i64,
    },
    /// Bỏ qua làm hết giờ luôn.
    TimeUp {
        session: GhepchuSession,
        skipped_answer: String,
    },
    Busy,
    NoGame,
    NotPlayer,
}

/// Store phiên Ghép Chữ theo nhóm — port `GhepchuServiceStore` của native
/// (bỏ lớp dispatcher JSON, giữ nguyên state machine).
#[derive(Debug, Default)]
pub struct GhepchuStore {
    sessions: HashMap<String, GhepchuSession>,
    next_token: u64,
}

impl GhepchuStore {
    pub fn get(&self, thread_id: &str) -> Option<GhepchuSession> {
        self.sessions.get(thread_id).cloned()
    }

    /// Nhóm đang có ván Ghép Chữ không — khớp `isBusy` của JS
    /// (starting, hoặc active còn giờ / đang xử lý / đang chờ trả lời).
    pub fn is_busy(&self, thread_id: &str, now_ms: i64) -> bool {
        let Some(session) = self.sessions.get(thread_id) else {
            return false;
        };
        session.status == GhepchuStatus::Starting
            || (session.status == GhepchuStatus::Active
                && (session.processing
                    || session.reply_pending
                    || session.remaining_seconds(now_ms) > 0))
    }

    fn next_session_token(&mut self) -> u64 {
        self.next_token = self.next_token.wrapping_add(1).max(1);
        self.next_token
    }

    /// Giữ chỗ mở ván mới. Trả `Err("RUNNING")` khi nhóm đang có ván.
    pub fn reserve_start(
        &mut self,
        thread_id: &str,
        player_id: &str,
        player_name: &str,
        now_ms: i64,
    ) -> Result<GhepchuSession, &'static str> {
        if let Some(current) = self.sessions.get(thread_id) {
            if current.status == GhepchuStatus::Starting
                || current.processing
                || (current.status == GhepchuStatus::Active
                    && current.remaining_seconds(now_ms) > 0)
            {
                return Err("RUNNING");
            }
        }
        let token = self.next_session_token();
        let session = GhepchuSession {
            thread_id: thread_id.to_string(),
            session_token: token,
            player_id: player_id.to_string(),
            player_name: player_name.chars().take(32).collect(),
            status: GhepchuStatus::Starting,
            score: 0,
            streak: 0,
            best_streak: 0,
            correct: 0,
            skipped: 0,
            wrong: 0,
            round: 0,
            used_answers: HashSet::new(),
            puzzle: None,
            started_at_ms: now_ms,
            ends_at_ms: now_ms.saturating_add(ROUND_SECONDS * 1_000),
            expiry_token: 0,
            processing: false,
            reply_pending: false,
            last_wrong_round: None,
            finished_at_ms: None,
        };
        self.sessions.insert(thread_id.to_string(), session.clone());
        Ok(session)
    }

    /// Hủy phiên đang `starting` (chuẩn bị câu đố lỗi) — khớp `fail_start`.
    pub fn fail_start(&mut self, thread_id: &str, token: u64) -> bool {
        let remove = self.sessions.get(thread_id).is_some_and(|session| {
            session.session_token == token && session.status == GhepchuStatus::Starting
        });
        if remove {
            self.sessions.remove(thread_id);
        }
        remove
    }

    fn set_puzzle(&mut self, session: &mut GhepchuSession, puzzle: GhepchuPuzzle) -> bool {
        if !is_playable_phrase(&puzzle.answer) || puzzle.letters.is_empty() {
            return false;
        }
        let normalized = normalize_answer(&puzzle.answer);
        if normalized.is_empty() {
            return false;
        }
        session.puzzle = Some(puzzle);
        session.used_answers.insert(normalized);
        session.round = session.round.saturating_add(1);
        true
    }

    /// Kích hoạt ván sau khi adapter chuẩn bị xong câu đố đầu.
    pub fn activate(
        &mut self,
        thread_id: &str,
        token: u64,
        puzzle: GhepchuPuzzle,
    ) -> Result<GhepchuSession, &'static str> {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return Err("CANCELLED");
        };
        if session.session_token != token || session.status != GhepchuStatus::Starting {
            return Err("CANCELLED");
        }
        if !self.set_puzzle(&mut session, puzzle) {
            return Err("INVALID_PUZZLE");
        }
        session.status = GhepchuStatus::Active;
        session.processing = false;
        self.sessions.insert(thread_id.to_string(), session.clone());
        Ok(session)
    }

    /// Nộp đáp án — khớp `begin_submit` của native.
    pub fn begin_submit(
        &mut self,
        thread_id: &str,
        player_id: &str,
        answer: &str,
        now_ms: i64,
    ) -> GhepchuSubmit {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return GhepchuSubmit::NoGame;
        };
        if session.status != GhepchuStatus::Active {
            return GhepchuSubmit::NoGame;
        }
        if session.player_id != player_id {
            return GhepchuSubmit::NotPlayer;
        }
        // Hết giờ kiểm tra TRƯỚC cờ processing: ván đã hết 90s (kể cả
        // đang chờ câu đố sau khi trả lời đúng/bỏ qua) thì kết thúc,
        // không trả Busy.
        if session.remaining_seconds(now_ms) <= 0 {
            session.status = GhepchuStatus::Finished;
            session.finished_at_ms = Some(now_ms);
            self.sessions.insert(thread_id.to_string(), session.clone());
            return GhepchuSubmit::TimeUp { session };
        }
        if session.processing {
            return GhepchuSubmit::Busy;
        }
        let submitted = normalize_answer(answer);
        let expected = session
            .puzzle
            .as_ref()
            .map(|puzzle| normalize_answer(&puzzle.answer))
            .unwrap_or_default();
        if submitted != expected {
            session.wrong = session.wrong.saturating_add(1);
            session.streak = 0;
            let remaining = session.remaining_seconds(now_ms);
            self.sessions.insert(thread_id.to_string(), session.clone());
            return GhepchuSubmit::Wrong { session, remaining };
        }
        session.correct = session.correct.saturating_add(1);
        session.score = session.score.saturating_add(CORRECT_POINTS);
        let streak = session.streak.saturating_add(1);
        session.streak = streak;
        session.best_streak = session.best_streak.max(streak);
        session.processing = true;
        let completed_answer = session
            .puzzle
            .as_ref()
            .map(|puzzle| puzzle.answer.clone())
            .unwrap_or_default();
        self.sessions.insert(thread_id.to_string(), session.clone());
        GhepchuSubmit::Correct {
            session,
            completed_answer,
            points: CORRECT_POINTS,
        }
    }

    /// Bỏ qua câu đố hiện tại (−5s) — khớp `begin_skip` của native.
    pub fn begin_skip(
        &mut self,
        thread_id: &str,
        player_id: &str,
        now_ms: i64,
    ) -> GhepchuSkip {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return GhepchuSkip::NoGame;
        };
        if session.status != GhepchuStatus::Active {
            return GhepchuSkip::NoGame;
        }
        if session.player_id != player_id {
            return GhepchuSkip::NotPlayer;
        }
        // Hết giờ kiểm tra TRƯỚC cờ processing (như begin_submit).
        if session.remaining_seconds(now_ms) <= 0 {
            session.status = GhepchuStatus::Finished;
            session.finished_at_ms = Some(now_ms);
            self.sessions.insert(thread_id.to_string(), session.clone());
            return GhepchuSkip::TimeUp {
                skipped_answer: session
                    .puzzle
                    .as_ref()
                    .map(|puzzle| puzzle.answer.clone())
                    .unwrap_or_default(),
                session,
            };
        }
        if session.processing {
            return GhepchuSkip::Busy;
        }
        let skipped_answer = session
            .puzzle
            .as_ref()
            .map(|puzzle| puzzle.answer.clone())
            .unwrap_or_default();
        session.skipped = session.skipped.saturating_add(1);
        session.streak = 0;
        session.ends_at_ms = session
            .ends_at_ms
            .saturating_sub(SKIP_PENALTY_SECONDS * 1_000);
        let remaining = session.remaining_seconds(now_ms);
        if remaining <= 0 {
            session.status = GhepchuStatus::Finished;
            session.finished_at_ms = Some(now_ms);
            self.sessions.insert(thread_id.to_string(), session.clone());
            return GhepchuSkip::TimeUp {
                session,
                skipped_answer,
            };
        }
        session.processing = true;
        self.sessions.insert(thread_id.to_string(), session.clone());
        GhepchuSkip::Next {
            session,
            skipped_answer,
            remaining,
        }
    }

    /// Đưa câu đố tiếp theo vào ván đang `processing` — khớp `advance`.
    pub fn advance(
        &mut self,
        thread_id: &str,
        token: u64,
        puzzle: GhepchuPuzzle,
    ) -> Result<GhepchuSession, &'static str> {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return Err("CANCELLED");
        };
        if session.session_token != token
            || session.status != GhepchuStatus::Active
            || !session.processing
        {
            return Err("CANCELLED");
        }
        if !self.set_puzzle(&mut session, puzzle) {
            return Err("INVALID_PUZZLE");
        }
        session.processing = false;
        self.sessions.insert(thread_id.to_string(), session.clone());
        Ok(session)
    }

    /// Hủy cờ `processing` khi chuẩn bị câu đố tiếp theo lỗi.
    pub fn abort_processing(&mut self, thread_id: &str, token: u64) -> bool {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return false;
        };
        if session.session_token != token || session.status != GhepchuStatus::Active {
            return false;
        }
        session.processing = false;
        self.sessions.insert(thread_id.to_string(), session);
        true
    }

    /// Đánh dấu adapter đang gửi câu trả lời (chặn timer hết giờ chen
    /// vào giữa chừng) — khớp `set_reply_pending`.
    pub fn set_reply_pending(&mut self, thread_id: &str, token: u64, pending: bool) -> bool {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return false;
        };
        if session.session_token != token || session.status != GhepchuStatus::Active {
            return false;
        }
        session.reply_pending = pending;
        self.sessions.insert(thread_id.to_string(), session);
        true
    }

    /// Hẹn hết giờ: trả (deadline, token) để adapter hẹn timer thật —
    /// khớp `schedule_expiry` của native.
    pub fn schedule_expiry(&mut self, thread_id: &str) -> Option<(i64, u64)> {
        let mut session = self.sessions.get(thread_id).cloned()?;
        if session.status != GhepchuStatus::Active {
            return None;
        }
        let deadline = session.ends_at_ms;
        if deadline <= 0 {
            return None;
        }
        session.expiry_token = session.expiry_token.saturating_add(1);
        let token = session.expiry_token;
        self.sessions.insert(thread_id.to_string(), session);
        Some((deadline, token))
    }

    /// Hết giờ: chỉ kết thúc khi đúng deadline + token, chưa hết
    /// `processing`/`reply_pending` — khớp `expire` của native.
    pub fn expire(
        &mut self,
        thread_id: &str,
        expected_deadline_ms: i64,
        expected_token: u64,
        now_ms: i64,
    ) -> Option<GhepchuSession> {
        let mut session = self.sessions.get(thread_id).cloned()?;
        if session.status != GhepchuStatus::Active {
            return None;
        }
        if session.ends_at_ms != expected_deadline_ms
            || session.expiry_token != expected_token
            || now_ms < expected_deadline_ms
            || session.processing
            || session.reply_pending
        {
            return None;
        }
        session.status = GhepchuStatus::Finished;
        session.finished_at_ms = Some(now_ms);
        self.sessions.insert(thread_id.to_string(), session.clone());
        Some(session)
    }

    /// Kết thúc ván ngay (hết giờ do nộp/bỏ qua) — khớp `finish`.
    pub fn finish(&mut self, thread_id: &str) -> Option<GhepchuSession> {
        let mut session = self.sessions.get(thread_id).cloned()?;
        if session.status == GhepchuStatus::Active {
            session.status = GhepchuStatus::Finished;
            self.sessions.insert(thread_id.to_string(), session.clone());
        }
        Some(session)
    }

    /// Dừng ván (`stop`/`lose`/`thua`) — khớp `stop` của native.
    pub fn stop(
        &mut self,
        thread_id: &str,
        player_id: &str,
        now_ms: i64,
    ) -> Result<GhepchuSession, &'static str> {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return Err("NO_GAME");
        };
        if session.status != GhepchuStatus::Active && session.status != GhepchuStatus::Starting {
            return Err("NO_GAME");
        }
        if session.player_id != player_id {
            return Err("NOT_PLAYER");
        }
        session.status = GhepchuStatus::Stopped;
        session.finished_at_ms = Some(now_ms);
        session.processing = false;
        self.sessions.insert(thread_id.to_string(), session.clone());
        Ok(session)
    }

    /// Ghi nhận đã báo sai ở vòng này (JS chỉ báo sai 1 lần/vòng).
    /// Trả true nếu đây là lần báo đầu của vòng (nên gửi), false nếu
    /// đã báo rồi.
    pub fn note_wrong_notice(&mut self, thread_id: &str, round: i64) -> bool {
        let Some(mut session) = self.sessions.get(thread_id).cloned() else {
            return false;
        };
        if session.last_wrong_round == Some(round) {
            return false;
        }
        session.last_wrong_round = Some(round);
        self.sessions.insert(thread_id.to_string(), session);
        true
    }

    /// Xóa phiên khỏi store (dọn sau khi đã báo kết quả).
    pub fn remove(&mut self, thread_id: &str) -> bool {
        self.sessions.remove(thread_id).is_some()
    }
}

/// Spec thẻ Canvas Ghép Chữ — đúng shape `render_ghepchu` đọc
/// (`render.rs`: `type` + status/remainingSeconds/score/streak/
/// bestStreak/correct/skipped/playerName/letters/clue/version/botName).
/// `letters` là chuỗi đã xáo (renderer đọc chuỗi, không phải mảng).
pub fn ghepchu_canvas_spec(session: &GhepchuSession, now_ms: i64, bot_name: &str) -> Value {
    let status = match session.status {
        GhepchuStatus::Starting => "starting",
        GhepchuStatus::Active => "active",
        GhepchuStatus::Finished => "finished",
        GhepchuStatus::Stopped => "stopped",
    };
    let letters = session
        .puzzle
        .as_ref()
        .map(|puzzle| puzzle.letters.concat())
        .unwrap_or_default();
    let clue = session
        .puzzle
        .as_ref()
        .map(|puzzle| puzzle.clue.clone())
        .unwrap_or_else(|| HINT_TEXT.to_string());
    json!({
        "type": "ghepchu",
        "status": status,
        "remainingSeconds": session.remaining_seconds(now_ms),
        "score": session.score,
        "streak": session.streak,
        "bestStreak": session.best_streak,
        "correct": session.correct,
        "skipped": session.skipped,
        "playerName": session.player_name,
        "requesterAvatarUrl": "",
        "letters": letters,
        "clue": clue,
        "version": CARD_VERSION,
        "botName": if bot_name.is_empty() { "JOHNTRAN" } else { bot_name },
    })
}

/// Text dự phòng khi render thẻ lỗi — khớp fallback trong JS
/// `sendGhepChuCard`.
pub fn ghepchu_fallback_text(session: &GhepchuSession, now_ms: i64) -> String {
    if session.status == GhepchuStatus::Active {
        let letters = session
            .puzzle
            .as_ref()
            .map(|puzzle| puzzle.letters.join(" "))
            .unwrap_or_default();
        let clue = session
            .puzzle
            .as_ref()
            .map(|puzzle| puzzle.clue.clone())
            .unwrap_or_default();
        format!(
            "🎮 GHÉP CHỮ • {}s\n🔤 {}\n💡 {}\n⭐ {} điểm • Chuỗi x{}",
            session.remaining_seconds(now_ms),
            letters,
            clue,
            session.score,
            session.streak
        )
    } else {
        format!(
            "🏁 KẾT THÚC GHÉP CHỮ\n⭐ {} điểm • Đúng {} câu • Bỏ qua {} câu",
            session.score, session.correct, session.skipped
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puzzle(answer: &str) -> GhepchuPuzzle {
        GhepchuPuzzle {
            answer: answer.to_string(),
            definition: "nghĩa thử".to_string(),
            dictionary_source: "test".to_string(),
            source: "fallback".to_string(),
            letters: format_puzzle_letters(answer),
            clue: HINT_TEXT.to_string(),
        }
    }

    fn reserve(store: &mut GhepchuStore, thread: &str, now: i64) -> GhepchuSession {
        store
            .reserve_start(thread, "p1", "Player 1", now)
            .expect("reserve ok")
    }

    #[test]
    fn chuan_hoa_dap_an_va_kha_nang_choi() {
        assert_eq!(normalize_answer(" TRÍ-TUỆ! "), "trítuệ");
        assert_eq!(normalize_phrase("  TRÍ--TUỆ!  "), "trí tuệ");
        assert!(is_playable_phrase("trí tuệ"));
        assert!(!is_playable_phrase("xin"));
        assert!(!is_playable_phrase("một hai ba bốn"));
        assert_eq!(
            format_puzzle_letters("trí tuệ"),
            vec!["T", "r", "í", "T", "u", "ệ"]
        );
    }

    #[test]
    fn xao_chu_giu_nguyen_tap_chu_va_doi_thu_tu() {
        let letters = format_puzzle_letters("trí tuệ");
        let mut rng = rand::thread_rng();
        let shuffled = shuffle_letters(&letters, &mut rng);
        let mut a = shuffled.clone();
        let mut b = letters.clone();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert_ne!(shuffled, letters);
    }

    #[test]
    fn kho_du_phong_du_30_muc_va_bo_qua_muc_da_dung() {
        assert_eq!(FALLBACK_WORD_BANK.len(), 30);
        let mut rng = rand::thread_rng();
        let used: HashSet<String> = ["trítuệ".to_string()].into_iter().collect();
        let picked = select_fallback_entry(&used, &mut rng);
        assert_ne!(normalize_answer(&picked.answer), "trítuệ");
        let all_used: HashSet<String> = FALLBACK_WORD_BANK
            .iter()
            .map(|(answer, _)| normalize_answer(answer))
            .collect();
        let cycled = select_fallback_entry(&all_used, &mut rng);
        assert!(FALLBACK_WORD_BANK
            .iter()
            .any(|(answer, _)| normalize_answer(answer) == normalize_answer(&cycled.answer)));
    }

    #[test]
    fn mo_van_dung_dap_an_dung_thi_chuan_bi_vong_moi() {
        let mut store = GhepchuStore::default();
        let reserved = reserve(&mut store, "gc-a", 1_000);
        assert!(matches!(
            store.reserve_start("gc-a", "p2", "P2", 1_000),
            Err("RUNNING")
        ));
        let active = store
            .activate("gc-a", reserved.session_token, puzzle("trí tuệ"))
            .expect("activate ok");
        assert_eq!(active.status, GhepchuStatus::Active);
        assert_eq!(active.round, 1);
        assert!(active.used_answers.contains("trítuệ"));

        let wrong = store.begin_submit("gc-a", "p1", "sai", 2_000);
        assert!(matches!(wrong, GhepchuSubmit::Wrong { .. }));
        if let GhepchuSubmit::Wrong { session, .. } = wrong {
            assert_eq!(session.wrong, 1);
            assert_eq!(session.streak, 0);
        }

        let accepted = store.begin_submit("gc-a", "p1", "trí tuệ", 3_000);
        let (session, completed, points) = match accepted {
            GhepchuSubmit::Correct {
                session,
                completed_answer,
                points,
            } => (session, completed_answer, points),
            other => panic!("phải Correct, nhận {other:?}"),
        };
        assert_eq!(completed, "trí tuệ");
        assert_eq!(points, CORRECT_POINTS);
        assert_eq!(session.score, 10);
        assert_eq!(session.streak, 1);
        assert!(session.processing);

        let advanced = store
            .advance("gc-a", reserved.session_token, puzzle("học sinh"))
            .expect("advance ok");
        assert_eq!(advanced.round, 2);
        assert!(!advanced.processing);
        assert!(advanced.used_answers.contains("họcsinh"));
    }

    #[test]
    fn bo_qua_tru_5_giay_va_het_gio_thi_ket_thuc() {
        let mut store = GhepchuStore::default();
        let reserved = reserve(&mut store, "gc-b", 1_000);
        store
            .activate("gc-b", reserved.session_token, puzzle("trí tuệ"))
            .unwrap();
        let skipped = store.begin_skip("gc-b", "p1", 2_000);
        match skipped {
            GhepchuSkip::Next {
                session, remaining, ..
            } => {
                assert_eq!(session.skipped, 1);
                assert_eq!(remaining, 84);
            }
            other => panic!("phải Next, nhận {other:?}"),
        }
        // Hết giờ khi nộp.
        let late = store.begin_submit("gc-b", "p1", "học sinh", 200_000);
        assert!(matches!(late, GhepchuSubmit::TimeUp { .. }));
    }

    #[test]
    fn het_gio_chi_khi_dung_deadline_va_token() {
        let mut store = GhepchuStore::default();
        let reserved = reserve(&mut store, "gc-c", 1_000);
        store
            .activate("gc-c", reserved.session_token, puzzle("trí tuệ"))
            .unwrap();
        let (deadline, token) = store.schedule_expiry("gc-c").unwrap();
        assert_eq!(deadline, 91_000);
        assert!(store.expire("gc-c", deadline, token, 90_999).is_none());
        let expired = store.expire("gc-c", deadline, token, 91_000).unwrap();
        assert_eq!(expired.status, GhepchuStatus::Finished);
        // Token cũ không dùng lại được.
        assert!(store.expire("gc-c", deadline, token, 92_000).is_none());
    }

    #[test]
    fn dung_van_va_chi_nguoi_choi_moi_dung_duoc() {
        let mut store = GhepchuStore::default();
        let reserved = reserve(&mut store, "gc-d", 1_000);
        store
            .activate("gc-d", reserved.session_token, puzzle("trí tuệ"))
            .unwrap();
        assert!(matches!(
            store.begin_submit("gc-d", "nguoi-la", "trí tuệ", 2_000),
            GhepchuSubmit::NotPlayer
        ));
        let stopped = store.stop("gc-d", "p1", 3_000).unwrap();
        assert_eq!(stopped.status, GhepchuStatus::Stopped);
    }

    #[test]
    fn spec_the_dung_shape_renderer_doc() {
        let mut store = GhepchuStore::default();
        let reserved = reserve(&mut store, "gc-e", 1_000);
        let active = store
            .activate("gc-e", reserved.session_token, puzzle("trí tuệ"))
            .unwrap();
        let spec = ghepchu_canvas_spec(&active, 2_000, "JOHNTRAN");
        assert_eq!(spec["type"], "ghepchu");
        assert_eq!(spec["status"], "active");
        assert_eq!(spec["remainingSeconds"], 89);
        assert_eq!(spec["score"], 0);
        assert_eq!(spec["playerName"], "Player 1");
        assert!(!spec["letters"].as_str().unwrap().is_empty());
        assert_eq!(spec["clue"], HINT_TEXT);
    }
}
