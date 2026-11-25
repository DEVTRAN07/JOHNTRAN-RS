use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

const ROUND_SECONDS: i64 = 90;
const CORRECT_POINTS: i64 = 10;

fn random_sample() -> Result<f64, String> {
    let mut bytes = [0_u8; 8];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("không thể tạo entropy cho Ghép Chữ: {error}"))?;
    let value = u64::from_ne_bytes(bytes) >> 11;
    Ok(value as f64 / 9_007_199_254_740_992.0)
}

fn generate_session_token() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| format!("không thể tạo mã phiên Ghép Chữ: {error}"))?;
    // UUID v4 layout matches the previous crypto.randomUUID() representation.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11],
        bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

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

const FALLBACK_WORD_BANK: &[(&str, &str)] = &[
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

#[derive(Default)]
pub struct GhepchuServiceStore {
    sessions: HashMap<String, Value>,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn integer(value: &Value, key: &str, fallback: i64) -> i64 {
    value.get(key)
        .and_then(|item| item.as_i64().or_else(|| {
            item.as_f64()
                .filter(|number| number.is_finite())
                .map(|number| number.floor() as i64)
        }))
        .unwrap_or(fallback)
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(string) => !string.is_empty(),
        _ => true,
    }
}

pub fn normalize_answer(value: &str) -> String {
    value.nfc()
        .collect::<String>()
        .to_lowercase()
        .chars()
        .filter(|character| character.is_alphabetic())
        .collect()
}

pub fn normalize_phrase(value: &str) -> String {
    let source = value.nfc().collect::<String>().to_lowercase();
    let mut output = String::new();
    let mut pending_space = false;
    for character in source.chars() {
        if character.is_alphabetic() {
            if pending_space && !output.is_empty() { output.push(' '); }
            output.push(character);
            pending_space = false;
        } else {
            pending_space = true;
        }
    }
    output.trim().to_string()
}

pub fn is_playable_phrase(value: &str) -> bool {
    let phrase = normalize_phrase(value);
    let words: Vec<&str> = phrase.split_whitespace().collect();
    if !(2..=3).contains(&words.len()) { return false; }
    let letters = phrase.chars().filter(|character| character.is_alphabetic()).count();
    (5..=14).contains(&letters) &&
        words.iter().all(|word| {
            let count = word.chars().count();
            (1..=9).contains(&count)
        })
}


fn suggestion_prefixes_json() -> Value {
    json!(SUGGESTION_PREFIXES)
}

fn select_suggestion_prefixes(payload: &Value) -> Result<Value, String> {
    // Preserve source order while eliminating duplicate prefixes before shuffle.
    let mut seen = HashSet::with_capacity(SUGGESTION_PREFIXES.len());
    let mut prefixes: Vec<String> = SUGGESTION_PREFIXES.iter()
        .filter_map(|prefix| {
            let value = (*prefix).to_string();
            if seen.insert(value.clone()) { Some(value) } else { None }
        })
        .collect();
    let samples = payload.get("samples").and_then(Value::as_array);
    let mut sample_index = 0usize;

    for index in (1..prefixes.len()).rev() {
        let sample = match samples {
            Some(items) => items.get(sample_index)
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
                .unwrap_or(0.0),
            None => random_sample()?,
        }.clamp(0.0, 1.0);
        let target = (sample * (index + 1) as f64)
            .floor().clamp(0.0, index as f64) as usize;
        prefixes.swap(index, target);
        sample_index += 1;
    }

    let limit = payload.get("limit").and_then(Value::as_u64)
        .unwrap_or(4).min(prefixes.len() as u64) as usize;
    Ok(Value::Array(prefixes.into_iter().take(limit).map(Value::String).collect()))
}

fn normalized_used_answers(payload: &Value) -> HashSet<String> {
    payload.get("usedAnswers")
        .and_then(Value::as_array)
        .map(|items| items.iter()
            .filter_map(Value::as_str)
            .map(normalize_answer)
            .collect())
        .unwrap_or_default()
}

fn sampled_index(length: usize, sample: Option<&Value>) -> Result<usize, String> {
    if length <= 1 { return Ok(0); }
    let value = match sample {
        Some(sample) => sample.as_f64()
            .filter(|value| value.is_finite())
            .unwrap_or(0.0),
        None => random_sample()?,
    }.clamp(0.0, 1.0);
    Ok((value * length as f64).floor().clamp(0.0, (length - 1) as f64) as usize)
}

fn fallback_word_bank_json() -> Value {
    Value::Array(FALLBACK_WORD_BANK.iter().map(|(answer, definition)| {
        json!({ "answer": answer, "definition": definition })
    }).collect())
}

fn select_fallback_entry(payload: &Value) -> Result<Value, String> {
    let used = normalized_used_answers(payload);
    let all: Vec<Value> = FALLBACK_WORD_BANK.iter().map(|(answer, definition)| {
        json!({
            "answer": normalize_phrase(answer),
            "definition": definition,
            "dictionarySource": "Kho dự phòng JOHNTRAN",
            "source": "fallback"
        })
    }).collect();
    let available: Vec<&Value> = all.iter()
        .filter(|entry| !used.contains(&normalize_answer(
            entry.get("answer").and_then(Value::as_str).unwrap_or("")
        )))
        .collect();
    let pool: Vec<&Value> = if available.is_empty() { all.iter().collect() } else { available };
    let index = sampled_index(pool.len(), payload.get("sample"))?;
    Ok(pool.get(index).map(|entry| (*entry).clone()).unwrap_or(Value::Null))
}

fn select_api_entry(payload: &Value) -> Result<Value, String> {
    let Some(entries) = payload.get("entries").and_then(Value::as_array) else {
        return Ok(Value::Null);
    };
    let used = normalized_used_answers(payload);
    let available: Vec<&Value> = entries.iter().filter(|item| {
        let key = item.get("key").and_then(Value::as_str)
            .or_else(|| item.get("entry").and_then(|entry| {
                entry.get("answer").and_then(Value::as_str)
            }))
            .unwrap_or("");
        !used.contains(&normalize_answer(key))
    }).collect();
    let index = sampled_index(available.len(), payload.get("sample"))?;
    Ok(available.get(index).map(|item| {
        item.get("entry").cloned().unwrap_or_else(|| (*item).clone())
    }).unwrap_or(Value::Null))
}

fn extract_suggestion_words(payload: &Value) -> Value {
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
        let Some(items) = container.as_array() else { continue; };
        for item in items {
            let candidate = if let Some(value) = item.as_str() {
                Some(value)
            } else {
                item.get("word").and_then(Value::as_str)
                    .or_else(|| item.get("term").and_then(Value::as_str))
                    .or_else(|| item.get("value").and_then(Value::as_str))
                    .or_else(|| item.get("text").and_then(Value::as_str))
                    .or_else(|| item.get("label").and_then(Value::as_str))
                    .or_else(|| item.get("suggestion").and_then(Value::as_str))
            };
            let Some(candidate) = candidate.map(str::trim).filter(|value| !value.is_empty()) else {
                continue;
            };
            let phrase = normalize_phrase(candidate);
            if is_playable_phrase(&phrase) && seen.insert(phrase.clone()) {
                words.push(Value::String(phrase));
            }
        }
    }

    Value::Array(words)
}

fn build_puzzle(payload: &Value) -> Value {
    let Some(entry) = payload.get("entry") else { return Value::Null; };
    let answer = text(entry, "answer");
    let Some(letters) = payload.get("letters").and_then(Value::as_array) else {
        return Value::Null;
    };
    if !is_playable_phrase(&answer) || letters.is_empty() ||
        !letters.iter().all(|letter| {
            letter.as_str().is_some_and(|value| !value.is_empty())
        })
    {
        return Value::Null;
    }

    let definition = text(entry, "definition");
    let dictionary_source = entry.get("dictionarySource").and_then(Value::as_str)
        .filter(|value| !value.is_empty()).unwrap_or("dict.minhqnd.com");
    let source = entry.get("source").and_then(Value::as_str)
        .filter(|value| !value.is_empty()).unwrap_or("api");

    json!({
        "answer": answer,
        "definition": definition,
        "dictionarySource": dictionary_source,
        "source": source,
        "letters": letters,
        "clue": text(payload, "clue")
    })
}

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

fn shuffle_puzzle_letters_once(
    letters: &[String],
    samples: Option<&Vec<Value>>,
) -> Result<Vec<String>, String> {
    let mut shuffled = letters.to_vec();
    let mut sample_index = 0usize;

    for index in (1..shuffled.len()).rev() {
        let sample = match samples {
            Some(items) => items.get(sample_index)
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
                .unwrap_or(0.0),
            None => random_sample()?,
        }.clamp(0.0, 1.0);
        let target = (sample * (index + 1) as f64)
            .floor()
            .clamp(0.0, index as f64) as usize;
        shuffled.swap(index, target);
        sample_index += 1;
    }

    // A deterministic injected random source can repeatedly produce the
    // identity permutation. Rotate in Rust so the puzzle never reveals
    // the answer's original letter order.
    if shuffled.len() > 1 && shuffled == letters {
        shuffled.rotate_left(1);
    }

    Ok(shuffled)
}

fn remaining_seconds(session: &Value, now: i64) -> i64 {
    let difference = integer(session, "endsAt", 0).saturating_sub(now);
    if difference <= 0 { 0 } else { (difference.saturating_add(999)) / 1_000 }
}

fn failure(code: &str, session: Option<&Value>) -> Value {
    match session {
        Some(session) => json!({ "ok": false, "code": code, "session": session }),
        None => json!({ "ok": false, "code": code }),
    }
}

fn set_puzzle(session: &mut Value, puzzle: &Value) -> bool {
    if !puzzle.is_object() { return false; }
    let answer = text(puzzle, "answer");
    let normalized = normalize_answer(&answer);
    let letters = puzzle.get("letters").and_then(Value::as_array);
    if !is_playable_phrase(&answer) || normalized.is_empty() ||
        !letters.is_some_and(|items| !items.is_empty())
    {
        return false;
    }

    session["puzzle"] = puzzle.clone();
    let mut used: Vec<String> = session.get("usedAnswers")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if !used.iter().any(|item| item == &normalized) {
        used.push(normalized);
    }
    session["usedAnswers"] = json!(used);
    session["round"] = json!(integer(session, "round", 0).saturating_add(1));
    true
}

impl GhepchuServiceStore {
    pub fn execute(&mut self, operation: &str, payload: Value) -> Result<Value, String> {
        let thread_id = text(&payload, "threadId").trim().to_string();
        let player_id = text(&payload, "playerId").trim().to_string();
        let session_token = text(&payload, "sessionToken");
        let now = integer(&payload, "now", 0);

        match operation {
            "suggestion_prefixes" => Ok(suggestion_prefixes_json()),
            "select_suggestion_prefixes" => Ok(select_suggestion_prefixes(&payload)?),
            "fallback_word_bank" => Ok(fallback_word_bank_json()),
            "select_fallback_entry" => Ok(select_fallback_entry(&payload)?),
            "select_api_entry" => Ok(select_api_entry(&payload)?),
            "extract_suggestion_words" => Ok(extract_suggestion_words(
                payload.get("payload").unwrap_or(&Value::Null)
            )),
            "build_puzzle" => Ok(build_puzzle(&payload)),
            "normalize_answer" => {
                Ok(json!(normalize_answer(&text(&payload, "value"))))
            }
            "normalize_phrase" => {
                Ok(json!(normalize_phrase(&text(&payload, "value"))))
            }
            "is_playable_phrase" => {
                Ok(json!(is_playable_phrase(&text(&payload, "value"))))
            }
            "format_puzzle_letters" => {
                Ok(json!(format_puzzle_letters(&text(&payload, "value"))))
            }
            "shuffle_once" => {
                let letters = payload.get("letters")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str)
                        .map(str::to_string).collect::<Vec<_>>())
                    .unwrap_or_default();
                let samples = payload.get("samples").and_then(Value::as_array);
                Ok(json!(shuffle_puzzle_letters_once(&letters, samples)?))
            }
            "reserve_start" => {
                if thread_id.is_empty() || player_id.is_empty() {
                    return Ok(failure("INVALID_CONTEXT", None));
                }
                let session_token = if session_token.trim().is_empty() {
                    generate_session_token().map_err(|error| error)?
                } else {
                    session_token.clone()
                };
                if let Some(current) = self.sessions.get(&thread_id) {
                    let status = text(current, "status");
                    if status == "starting" ||
                        js_truthy(current.get("processing").unwrap_or(&Value::Null)) ||
                        (status == "active" && remaining_seconds(current, now) > 0)
                    {
                        return Ok(failure("RUNNING", Some(current)));
                    }
                }

                let player_name = payload.get("playerName").and_then(Value::as_str)
                    .filter(|value| !value.is_empty()).unwrap_or("Người chơi")
                    .chars().take(32).collect::<String>();
                let session = json!({
                    "threadId": thread_id,
                    "sessionToken": session_token,
                    "playerId": player_id,
                    "playerName": player_name,
                    "requesterAvatarUrl": text(&payload, "avatarUrl"),
                    "status": "starting",
                    "processing": false,
                    "replyPending": false,
                    "startedAt": now,
                    "endsAt": now.saturating_add(ROUND_SECONDS * 1_000),
                    "expiryDeadlineAt": now.saturating_add(ROUND_SECONDS * 1_000),
                    "_expiryToken": 0,
                    "finishedAt": Value::Null,
                    "score": 0,
                    "streak": 0,
                    "bestStreak": 0,
                    "correct": 0,
                    "skipped": 0,
                    "wrong": 0,
                    "round": 0,
                    "usedAnswers": [],
                    "puzzle": Value::Null
                });
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "activate" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("CANCELLED", None));
                };
                if text(&session, "sessionToken") != session_token ||
                    text(&session, "status") != "starting"
                {
                    return Ok(failure("CANCELLED", Some(&session)));
                }
                let Some(puzzle) = payload.get("puzzle") else {
                    return Ok(failure("INVALID_PUZZLE", Some(&session)));
                };
                if !set_puzzle(&mut session, puzzle) {
                    return Ok(failure("INVALID_PUZZLE", Some(&session)));
                }
                session["status"] = json!("active");
                session["processing"] = json!(false);
                session["expiryDeadlineAt"] = json!(integer(&session, "endsAt", 0));
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "fail_start" => {
                let should_remove = self.sessions.get(&thread_id).is_some_and(|session| {
                    text(session, "sessionToken") == session_token &&
                        text(session, "status") == "starting"
                });
                if should_remove { self.sessions.remove(&thread_id); }
                Ok(json!(should_remove))
            }
            "begin_submit" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if text(&session, "status") != "active" {
                    return Ok(failure("NO_GAME", Some(&session)));
                }
                if text(&session, "playerId") != player_id {
                    return Ok(failure("NOT_PLAYER", Some(&session)));
                }
                if js_truthy(session.get("processing").unwrap_or(&Value::Null)) {
                    return Ok(failure("BUSY", Some(&session)));
                }
                if remaining_seconds(&session, now) <= 0 {
                    session["status"] = json!("finished");
                    session["finishedAt"] = json!(now);
                    self.sessions.insert(thread_id, session.clone());
                    return Ok(json!({ "ok": false, "code": "TIME_UP", "session": session }));
                }

                let submitted = normalize_answer(&text(&payload, "answer"));
                let expected = normalize_answer(&text(
                    session.get("puzzle").unwrap_or(&Value::Null), "answer"
                ));
                if submitted != expected {
                    session["wrong"] = json!(integer(&session, "wrong", 0).saturating_add(1));
                    session["streak"] = json!(0);
                    let remaining = remaining_seconds(&session, now);
                    self.sessions.insert(thread_id, session.clone());
                    return Ok(json!({
                        "ok": false,
                        "code": "WRONG",
                        "session": session,
                        "remaining": remaining
                    }));
                }

                session["correct"] = json!(integer(&session, "correct", 0).saturating_add(1));
                session["score"] = json!(integer(&session, "score", 0).saturating_add(CORRECT_POINTS));
                let streak = integer(&session, "streak", 0).saturating_add(1);
                session["streak"] = json!(streak);
                session["bestStreak"] = json!(integer(&session, "bestStreak", 0).max(streak));
                session["processing"] = json!(true);
                let completed_answer = text(session.get("puzzle").unwrap_or(&Value::Null), "answer");
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({
                    "ok": true,
                    "code": "PREPARE_NEXT",
                    "completedAnswer": completed_answer,
                    "points": CORRECT_POINTS,
                    "session": session,
                    "sessionToken": session_token
                }))
            }
            "begin_skip" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                if text(&session, "status") != "active" {
                    return Ok(failure("NO_GAME", Some(&session)));
                }
                if text(&session, "playerId") != player_id {
                    return Ok(failure("NOT_PLAYER", Some(&session)));
                }
                if js_truthy(session.get("processing").unwrap_or(&Value::Null)) {
                    return Ok(failure("BUSY", Some(&session)));
                }
                if remaining_seconds(&session, now) <= 0 {
                    session["status"] = json!("finished");
                    session["finishedAt"] = json!(now);
                    self.sessions.insert(thread_id, session.clone());
                    return Ok(json!({
                        "ok": false, "code": "TIME_UP", "session": session
                    }));
                }

                let skipped_answer = text(session.get("puzzle").unwrap_or(&Value::Null), "answer");
                session["skipped"] = json!(integer(&session, "skipped", 0).saturating_add(1));
                session["streak"] = json!(0);
                session["endsAt"] = json!(integer(&session, "endsAt", 0).saturating_sub(5_000));
                let remaining = remaining_seconds(&session, now);
                if remaining <= 0 {
                    session["status"] = json!("finished");
                    session["finishedAt"] = json!(now);
                    self.sessions.insert(thread_id, session.clone());
                    return Ok(json!({
                        "ok": true,
                        "code": "TIME_UP",
                        "skippedAnswer": skipped_answer,
                        "session": session,
                        "remaining": 0
                    }));
                }

                session["processing"] = json!(true);
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({
                    "ok": true,
                    "code": "PREPARE_NEXT",
                    "skippedAnswer": skipped_answer,
                    "session": session,
                    "sessionToken": session_token,
                    "remaining": remaining
                }))
            }
            "advance" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("CANCELLED", None));
                };
                if text(&session, "sessionToken") != session_token ||
                    text(&session, "status") != "active" ||
                    !js_truthy(session.get("processing").unwrap_or(&Value::Null))
                {
                    return Ok(failure("CANCELLED", Some(&session)));
                }
                let Some(puzzle) = payload.get("puzzle") else {
                    return Ok(failure("INVALID_PUZZLE", Some(&session)));
                };
                if !set_puzzle(&mut session, puzzle) {
                    return Ok(failure("INVALID_PUZZLE", Some(&session)));
                }
                session["processing"] = json!(false);
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "abort_processing" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(json!(false));
                };
                if text(&session, "sessionToken") != session_token ||
                    text(&session, "status") != "active"
                {
                    return Ok(json!(false));
                }
                session["processing"] = json!(false);
                self.sessions.insert(thread_id, session);
                Ok(json!(true))
            }
            "set_reply_pending" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&session, "sessionToken") != session_token ||
                    text(&session, "status") != "active"
                {
                    return Ok(Value::Null);
                }
                let pending = payload.get("pending").and_then(Value::as_bool).unwrap_or(false);
                session["replyPending"] = json!(pending);
                self.sessions.insert(thread_id, session.clone());
                Ok(session)
            }
            "update_player_profile" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                let status = text(&session, "status");
                if text(&session, "sessionToken") != session_token ||
                    (status != "starting" && status != "active")
                {
                    return Ok(Value::Null);
                }
                if let Some(name) = payload.get("playerName").and_then(Value::as_str) {
                    let name = name.chars().take(32).collect::<String>();
                    if !name.is_empty() {
                        session["playerName"] = json!(name);
                    }
                }
                let avatar_url = payload.get("avatarUrl")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                session["requesterAvatarUrl"] = json!(avatar_url);
                self.sessions.insert(thread_id, session.clone());
                Ok(session)
            }
            "get" => Ok(self.sessions.get(&thread_id).cloned().unwrap_or(Value::Null)),
            "is_busy" => {
                let Some(session) = self.sessions.get(&thread_id) else { return Ok(json!(false)); };
                let status = text(session, "status");
                let busy = status == "starting" || (status == "active" &&
                    (js_truthy(session.get("processing").unwrap_or(&Value::Null)) ||
                     js_truthy(session.get("replyPending").unwrap_or(&Value::Null)) ||
                     remaining_seconds(session, now) > 0));
                Ok(json!(busy))
            }
            "remaining_seconds" => {
                let remaining = self.sessions.get(&thread_id)
                    .map(|session| remaining_seconds(session, now)).unwrap_or(0);
                Ok(json!(remaining))
            }
            "schedule_expiry" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&session, "status") != "active" {
                    return Ok(Value::Null);
                }
                let deadline = integer(&session, "endsAt", 0);
                if deadline <= 0 {
                    return Ok(Value::Null);
                }
                let token = integer(&session, "_expiryToken", 0).saturating_add(1);
                session["expiryDeadlineAt"] = json!(deadline);
                session["_expiryToken"] = json!(token);
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({
                    "session": session,
                    "deadlineAt": deadline,
                    "timeoutToken": token
                }))
            }
            "expire" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&session, "status") != "active" {
                    return Ok(Value::Null);
                }
                let deadline = integer(&payload, "expectedDeadlineAt", -1);
                let token = integer(&payload, "expectedTimeoutToken", -1);
                let now = integer(&payload, "now", 0);
                if deadline < 0 || token < 0 ||
                    integer(&session, "expiryDeadlineAt", -2) != deadline ||
                    integer(&session, "_expiryToken", -2) != token ||
                    integer(&session, "endsAt", -1) != deadline ||
                    now < deadline ||
                    js_truthy(session.get("processing").unwrap_or(&Value::Null)) ||
                    js_truthy(session.get("replyPending").unwrap_or(&Value::Null))
                {
                    return Ok(Value::Null);
                }
                session["status"] = json!("finished");
                session["finishedAt"] = json!(now);
                self.sessions.insert(thread_id, session.clone());
                Ok(session)
            }
            "finish" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(Value::Null);
                };
                if text(&session, "status") == "active" {
                    session["status"] = json!("finished");
                    session["finishedAt"] = json!(now);
                    self.sessions.insert(thread_id, session.clone());
                }
                Ok(session)
            }
            "stop" => {
                let Some(mut session) = self.sessions.get(&thread_id).cloned() else {
                    return Ok(failure("NO_GAME", None));
                };
                let status = text(&session, "status");
                if status != "active" && status != "starting" {
                    return Ok(failure("NO_GAME", Some(&session)));
                }
                if text(&session, "playerId") != player_id {
                    return Ok(failure("NOT_PLAYER", Some(&session)));
                }
                session["status"] = json!("stopped");
                session["finishedAt"] = json!(now);
                session["processing"] = json!(false);
                self.sessions.insert(thread_id, session.clone());
                Ok(json!({ "ok": true, "session": session }))
            }
            "remove" => Ok(json!(self.sessions.remove(&thread_id).is_some())),
            "clear" => {
                let count = self.sessions.len();
                self.sessions.clear();
                Ok(json!(count))
            }
            "list" => Ok(Value::Array(self.sessions.values().cloned().collect())),
            _ => Err(format!("unknown Ghép Chữ service operation: {operation}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puzzle(answer: &str) -> Value {
        json!({
            "answer": answer,
            "definition": "test",
            "dictionarySource": "test",
            "source": "fallback",
            "letters": ["T", "r", "í", "T", "u", "ệ"],
            "clue": "hint"
        })
    }

    fn reserve(store: &mut GhepchuServiceStore, thread: &str, token: &str, now: i64) -> Value {
        store.execute("reserve_start", json!({
            "threadId": thread,
            "playerId": "p1",
            "playerName": "Player 1",
            "sessionToken": token,
            "now": now
        })).unwrap()
    }

    #[test]
    fn javascript_millisecond_float_timestamps_keep_the_round_deadline() {
        let now = 1_795_568_682_521_i64;
        let mut store = GhepchuServiceStore::default();
        let reserved = store.execute("reserve_start", json!({
            "threadId": "ghep-float-clock",
            "playerId": "p1",
            "playerName": "Player",
            "sessionToken": "ghep-float-token",
            "now": now as f64
        })).unwrap();

        assert_eq!(reserved["ok"], true);
        assert_eq!(reserved["session"]["startedAt"], now);
        assert_eq!(reserved["session"]["endsAt"], now + 90_000);

        let active = store.execute("activate", json!({
            "threadId": "ghep-float-clock",
            "sessionToken": "ghep-float-token",
            "puzzle": puzzle("trí tuệ"),
            "now": now as f64
        })).unwrap();
        assert_eq!(active["session"]["status"], "active");

        let busy = store.execute("is_busy", json!({
            "threadId": "ghep-float-clock",
            "now": now as f64
        })).unwrap();
        assert_eq!(busy, true);
    }

    #[test]
    fn expiry_ticket_rejects_early_stale_and_processing_callbacks() {
        let mut store = GhepchuServiceStore::default();
        reserve(&mut store, "ghep-expiry-ticket", "ghep-token", 1_000);
        let activated = store.execute("activate", json!({
            "threadId":"ghep-expiry-ticket",
            "sessionToken":"ghep-token",
            "puzzle":puzzle("trí tuệ"),
            "now":1_000
        })).unwrap();
        assert_eq!(activated["ok"], true);

        let profiled = store.execute("update_player_profile", json!({
            "threadId":"ghep-expiry-ticket",
            "sessionToken":"ghep-token",
            "playerName":"Updated Player",
            "avatarUrl":"https://example.com/avatar.png"
        })).unwrap();
        assert_eq!(profiled["playerName"], "Updated Player");
        assert_eq!(profiled["requesterAvatarUrl"], "https://example.com/avatar.png");

        let first = store.execute("schedule_expiry", json!({
            "threadId":"ghep-expiry-ticket"
        })).unwrap();
        assert_eq!(first["deadlineAt"], 91_000);

        let early = store.execute("expire", json!({
            "threadId":"ghep-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":90_999
        })).unwrap();
        assert!(early.is_null());

        let pending = store.execute("set_reply_pending", json!({
            "threadId":"ghep-expiry-ticket",
            "sessionToken":"ghep-token",
            "pending":true
        })).unwrap();
        assert_eq!(pending["replyPending"], true);
        let blocked_reply = store.execute("expire", json!({
            "threadId":"ghep-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":91_000
        })).unwrap();
        assert!(blocked_reply.is_null());
        store.execute("set_reply_pending", json!({
            "threadId":"ghep-expiry-ticket",
            "sessionToken":"ghep-token",
            "pending":false
        })).unwrap();

        let mut processing = store.sessions.get("ghep-expiry-ticket").cloned().unwrap();
        processing["processing"] = json!(true);
        store.sessions.insert("ghep-expiry-ticket".to_string(), processing);
        let blocked = store.execute("expire", json!({
            "threadId":"ghep-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":91_000
        })).unwrap();
        assert!(blocked.is_null());

        let mut resumed = store.sessions.get("ghep-expiry-ticket").cloned().unwrap();
        resumed["processing"] = json!(false);
        resumed["replyPending"] = json!(false);
        store.sessions.insert("ghep-expiry-ticket".to_string(), resumed);
        let second = store.execute("schedule_expiry", json!({
            "threadId":"ghep-expiry-ticket"
        })).unwrap();
        assert_ne!(first["timeoutToken"], second["timeoutToken"]);
        let stale = store.execute("expire", json!({
            "threadId":"ghep-expiry-ticket",
            "expectedDeadlineAt":first["deadlineAt"],
            "expectedTimeoutToken":first["timeoutToken"],
            "now":91_000
        })).unwrap();
        assert!(stale.is_null());

        let expired = store.execute("expire", json!({
            "threadId":"ghep-expiry-ticket",
            "expectedDeadlineAt":second["deadlineAt"],
            "expectedTimeoutToken":second["timeoutToken"],
            "now":91_000
        })).unwrap();
        assert_eq!(expired["status"], "finished");
        assert_eq!(expired["finishedAt"], 91_000);
    }

    #[test]
    fn normalizes_vietnamese_answers_and_validates_playable_phrases() {
        assert_eq!(normalize_answer(" TRÍ-TUỆ! "), "trítuệ");
        assert_eq!(normalize_phrase("  TRÍ--TUỆ!  "), "trí tuệ");
        assert!(is_playable_phrase("trí tuệ"));
        assert!(!is_playable_phrase("xin"));
        assert!(!is_playable_phrase("một hai ba bốn"));
    }

    #[test]
    fn exposes_vietnamese_puzzle_helpers_through_the_service_dispatcher() {
        let mut store = GhepchuServiceStore::default();

        assert_eq!(
            store.execute("normalize_answer", json!({"value":" TRÍ-TUỆ! "})).unwrap(),
            json!("trítuệ")
        );
        assert_eq!(
            store.execute("normalize_phrase", json!({"value":"  TRÍ--TUỆ!  "})).unwrap(),
            json!("trí tuệ")
        );
        assert_eq!(
            store.execute("is_playable_phrase", json!({"value":"trí tuệ"})).unwrap(),
            json!(true)
        );
        assert_eq!(
            store.execute("format_puzzle_letters", json!({"value":"trí tuệ"})).unwrap(),
            json!(["T", "r", "í", "T", "u", "ệ"])
        );
    }

    #[test]
    fn shuffles_puzzle_letters_with_javascript_supplied_random_samples() {
        let original = vec!["T", "r", "í", "T", "u", "ệ"];
        let identity_samples = vec![json!(1.0); original.len() - 1];
        let forced = shuffle_puzzle_letters_once(
            &original.iter().map(|value| value.to_string()).collect::<Vec<_>>(),
            Some(&identity_samples)
        ).unwrap();
        assert_ne!(forced, original.iter().map(|value| value.to_string()).collect::<Vec<_>>());
        let mut forced_sorted = forced.clone();
        forced_sorted.sort();
        let mut expected_sorted = original.iter().map(|value| value.to_string()).collect::<Vec<_>>();
        expected_sorted.sort();
        assert_eq!(forced_sorted, expected_sorted);
        let mut store = GhepchuServiceStore::default();
        let result = store.execute("shuffle_once", json!({
            "letters":["T", "r", "í", "T", "u", "ệ"],
            "samples":[0.0, 0.0, 0.0, 0.0, 0.0]
        })).unwrap();
        assert_eq!(result, json!(["r", "í", "T", "u", "ệ", "T"]));
    }

    #[test]
    fn selects_dictionary_prefixes_deterministically_in_rust() {
        let mut store = GhepchuServiceStore::default();
        let prefixes = store.execute("suggestion_prefixes", json!({})).unwrap();
        assert_eq!(prefixes.as_array().unwrap().len(), SUGGESTION_PREFIXES.len());
        assert_eq!(prefixes[0], SUGGESTION_PREFIXES[0]);

        let samples = vec![json!(0.0); SUGGESTION_PREFIXES.len().saturating_sub(1)];
        let selected = store.execute("select_suggestion_prefixes", json!({
            "samples": samples,
            "limit": 4
        })).unwrap();
        assert_eq!(selected.as_array().unwrap().len(), 4);
        assert_eq!(selected[0], SUGGESTION_PREFIXES[1]);
    }

    #[test]
    fn owns_the_fallback_dictionary_and_skips_used_phrases_before_cycling() {
        let mut store = GhepchuServiceStore::default();
        let bank = store.execute("fallback_word_bank", json!({})).unwrap();
        assert_eq!(bank.as_array().unwrap().len(), 30);
        assert_eq!(bank[0]["answer"], "trí tuệ");

        let selected = store.execute("select_fallback_entry", json!({
            "usedAnswers": ["trítuệ"],
            "sample": 0.0
        })).unwrap();
        assert_eq!(selected["answer"], "học sinh");
        assert_eq!(selected["source"], "fallback");

        let used: Vec<String> = bank.as_array().unwrap().iter()
            .filter_map(|entry| entry.get("answer").and_then(Value::as_str))
            .map(normalize_answer)
            .collect();
        let cycled = store.execute("select_fallback_entry", json!({
            "usedAnswers": used,
            "sample": 0.0
        })).unwrap();
        assert_eq!(cycled["answer"], "trí tuệ");
    }

    #[test]
    fn random_game_choices_use_rust_entropy_when_samples_are_not_injected() {
        let mut store = GhepchuServiceStore::default();

        let shuffled = store.execute("shuffle_once", json!({
            "letters": ["T", "r", "í", "T", "u", "ệ"]
        })).unwrap();
        let mut actual: Vec<String> = shuffled.as_array().unwrap().iter()
            .filter_map(Value::as_str).map(str::to_string).collect();
        let mut expected = vec!["T", "r", "í", "T", "u", "ệ"]
            .into_iter().map(str::to_string).collect::<Vec<_>>();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);

        let selected = store.execute("select_fallback_entry", json!({
            "usedAnswers": ["trítuệ"]
        })).unwrap();
        assert!(selected.is_object());
        assert_ne!(normalize_answer(&text(&selected, "answer")), "trítuệ");

        let selected_api = store.execute("select_api_entry", json!({
            "entries": [
                {"key":"trítuệ","entry":{"answer":"trí tuệ"}},
                {"key":"họcsinh","entry":{"answer":"học sinh"}}
            ],
            "usedAnswers": ["trí tuệ"]
        })).unwrap();
        assert_eq!(selected_api["answer"], "học sinh");

        let prefixes = store.execute("select_suggestion_prefixes", json!({"limit": 8})).unwrap();
        let values: Vec<String> = prefixes.as_array().unwrap().iter()
            .filter_map(Value::as_str).map(str::to_string).collect();
        assert_eq!(values.len(), 8);
        assert_eq!(values.iter().collect::<HashSet<_>>().len(), 8);
    }

    #[test]
    fn builds_compatible_puzzle_payloads_from_dictionary_entries() {
        let mut store = GhepchuServiceStore::default();
        let puzzle = store.execute("build_puzzle", json!({
            "entry": {
                "answer": "trí tuệ",
                "definition": "Nghĩa thử nghiệm",
                "dictionarySource": "Test Dictionary",
                "source": "api"
            },
            "letters": ["T", "r", "í", "T", "u", "ệ"],
            "clue": "hint"
        })).unwrap();
        assert_eq!(puzzle["answer"], "trí tuệ");
        assert_eq!(puzzle["definition"], "Nghĩa thử nghiệm");
        assert_eq!(puzzle["dictionarySource"], "Test Dictionary");
        assert_eq!(puzzle["source"], "api");
        assert_eq!(puzzle["letters"].as_array().unwrap().len(), 6);
        assert_eq!(puzzle["clue"], "hint");

        let invalid = store.execute("build_puzzle", json!({
            "entry": { "answer": "xin" },
            "letters": ["X", "i", "n"],
            "clue": "hint"
        })).unwrap();
        assert!(invalid.is_null());
    }

    #[test]
    fn extracts_and_deduplicates_playable_words_from_dictionary_response_shapes() {
        let mut store = GhepchuServiceStore::default();
        let words = store.execute("extract_suggestion_words", json!({
            "payload": {
                "suggestions": ["trí tuệ", "xin", { "word": "học sinh" }],
                "data": {
                    "results": ["mặt trời", "TRÍ TUỆ", { "term": "bầu trời" }]
                }
            }
        })).unwrap();
        assert_eq!(words, json!(["trí tuệ", "học sinh", "mặt trời", "bầu trời"]));
    }

    #[test]
    fn selects_api_dictionary_entries_that_have_not_been_used() {
        let mut store = GhepchuServiceStore::default();
        let selected = store.execute("select_api_entry", json!({
            "entries": [
                { "key": "trítuệ", "entry": { "answer": "trí tuệ", "source": "api" } },
                { "key": "họcsinh", "entry": { "answer": "học sinh", "source": "api" } }
            ],
            "usedAnswers": ["trí tuệ"],
            "sample": 0.0
        })).unwrap();
        assert_eq!(selected["answer"], "học sinh");
        assert_eq!(selected["source"], "api");

        let unavailable = store.execute("select_api_entry", json!({
            "entries": [{ "key": "trítuệ", "entry": { "answer": "trí tuệ" } }],
            "usedAnswers": ["trítuệ"],
            "sample": 0.0
        })).unwrap();
        assert!(unavailable.is_null());
    }

    #[test]
    fn reserve_start_generates_unique_uuid_tokens_when_none_are_supplied() {
        let mut store = GhepchuServiceStore::default();
        let mut tokens = HashSet::new();

        for index in 0..32 {
            let thread_id = format!("ghepchu-generated-token-{index}");
            let result = store.execute("reserve_start", json!({
                "threadId": thread_id,
                "playerId": format!("player-{index}"),
                "playerName": "Player",
                "now": 1_000_i64 + index as i64
            })).unwrap();

            assert_eq!(result["ok"], true);
            let token = text(&result["session"], "sessionToken");
            assert_eq!(token.len(), 36);
            assert_eq!(&token[8..9], "-");
            assert_eq!(&token[13..14], "-");
            assert_eq!(&token[18..19], "-");
            assert_eq!(&token[23..24], "-");
            assert_eq!(&token[14..15], "4");
            assert!(matches!(&token[19..20], "8" | "9" | "a" | "b"));
            assert!(tokens.insert(token));
        }
    }

    #[test]
    fn reserves_a_group_and_advances_correct_answers_once() {
        let mut store = GhepchuServiceStore::default();
        let reserved = reserve(&mut store, "ghepchu-a", "token-a", 1_000);
        assert_eq!(reserved["ok"], true);
        assert_eq!(reserve(&mut store, "ghepchu-a", "token-b", 1_000)["code"], "RUNNING");

        let active = store.execute("activate", json!({
            "threadId":"ghepchu-a","sessionToken":"token-a","puzzle":puzzle("trí tuệ")
        })).unwrap();
        assert_eq!(active["session"]["status"], "active");
        assert_eq!(active["session"]["round"], 1);
        assert_eq!(active["session"]["usedAnswers"][0], "trítuệ");

        let wrong = store.execute("begin_submit", json!({
            "threadId":"ghepchu-a","playerId":"p1","answer":"sai","now":2_000
        })).unwrap();
        assert_eq!(wrong["code"], "WRONG");
        assert_eq!(wrong["session"]["wrong"], 1);
        assert_eq!(wrong["session"]["processing"], false);

        let accepted = store.execute("begin_submit", json!({
            "threadId":"ghepchu-a","playerId":"p1","answer":"TRÍ TUỆ!","now":2_000
        })).unwrap();
        assert_eq!(accepted["code"], "PREPARE_NEXT");
        assert_eq!(accepted["session"]["score"], 10);
        assert_eq!(accepted["session"]["correct"], 1);
        assert_eq!(accepted["session"]["processing"], true);

        assert_eq!(store.execute("begin_skip", json!({
            "threadId":"ghepchu-a","playerId":"p1","now":2_000
        })).unwrap()["code"], "BUSY");

        let advanced = store.execute("advance", json!({
            "threadId":"ghepchu-a","sessionToken":"token-a","puzzle":puzzle("học sinh")
        })).unwrap();
        assert_eq!(advanced["session"]["round"], 2);
        assert_eq!(advanced["session"]["processing"], false);
        assert_eq!(advanced["session"]["usedAnswers"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn skip_consumes_five_seconds_and_timeout_finishes_the_round() {
        let mut store = GhepchuServiceStore::default();
        reserve(&mut store, "ghepchu-b", "token-b", 1_000);
        store.execute("activate", json!({
            "threadId":"ghepchu-b","sessionToken":"token-b","puzzle":puzzle("trí tuệ")
        })).unwrap();

        let skipped = store.execute("begin_skip", json!({
            "threadId":"ghepchu-b","playerId":"p1","now":2_000
        })).unwrap();
        assert_eq!(skipped["code"], "PREPARE_NEXT");
        assert_eq!(skipped["session"]["skipped"], 1);
        assert_eq!(skipped["session"]["endsAt"], 86_000);
        store.execute("advance", json!({
            "threadId":"ghepchu-b","sessionToken":"token-b","puzzle":puzzle("học sinh")
        })).unwrap();

        let expired = store.execute("begin_submit", json!({
            "threadId":"ghepchu-b","playerId":"p1","answer":"học sinh","now":86_001
        })).unwrap();
        assert_eq!(expired["code"], "TIME_UP");
        assert_eq!(expired["session"]["status"], "finished");
        assert_eq!(expired["session"]["finishedAt"], 86_001);
    }

    #[test]
    fn stale_async_puzzle_completion_cannot_overwrite_a_replacement_session() {
        let mut store = GhepchuServiceStore::default();
        reserve(&mut store, "ghepchu-c", "token-old", 1_000);
        store.execute("activate", json!({
            "threadId":"ghepchu-c","sessionToken":"token-old","puzzle":puzzle("trí tuệ")
        })).unwrap();
        store.execute("begin_submit", json!({
            "threadId":"ghepchu-c","playerId":"p1","answer":"trí tuệ","now":2_000
        })).unwrap();
        store.execute("stop", json!({
            "threadId":"ghepchu-c","playerId":"p1","sessionToken":"token-old","now":3_000
        })).unwrap();
        let replacement = reserve(&mut store, "ghepchu-c", "token-new", 4_000);
        assert_eq!(replacement["ok"], true);
        let stale = store.execute("advance", json!({
            "threadId":"ghepchu-c","sessionToken":"token-old","puzzle":puzzle("học sinh")
        })).unwrap();
        assert_eq!(stale["code"], "CANCELLED");
        assert_eq!(store.execute("get", json!({"threadId":"ghepchu-c"})).unwrap()["sessionToken"], "token-new");
    }
}
