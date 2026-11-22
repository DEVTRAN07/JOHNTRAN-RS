use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

const ROUND_SECONDS: i64 = 90;
const CORRECT_POINTS: i64 = 10;

#[derive(Default)]
pub struct GhepchuServiceStore {
    sessions: HashMap<String, Value>,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn integer(value: &Value, key: &str, fallback: i64) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(fallback)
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

fn shuffle_puzzle_letters_once(letters: &[String], samples: &[Value]) -> Vec<String> {
    let mut shuffled = letters.to_vec();
    let mut sample_index = 0usize;

    for index in (1..shuffled.len()).rev() {
        let sample = samples.get(sample_index)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .unwrap_or(0.0);
        let target = (sample * (index + 1) as f64)
            .floor()
            .clamp(0.0, index as f64) as usize;
        shuffled.swap(index, target);
        sample_index += 1;
    }

    shuffled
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
                let samples = payload.get("samples")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                Ok(json!(shuffle_puzzle_letters_once(&letters, &samples)))
            }
            "reserve_start" => {
                if thread_id.is_empty() || player_id.is_empty() || session_token.is_empty() {
                    return Ok(failure("INVALID_CONTEXT", None));
                }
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
        let mut store = GhepchuServiceStore::default();
        let result = store.execute("shuffle_once", json!({
            "letters":["T", "r", "í", "T", "u", "ệ"],
            "samples":[0.0, 0.0, 0.0, 0.0, 0.0]
        })).unwrap();
        assert_eq!(result, json!(["r", "í", "T", "u", "ệ", "T"]));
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
